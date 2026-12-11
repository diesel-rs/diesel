use std::borrow::Cow;
use std::collections::HashMap;

use diesel::result::Error::NotFound;
use diesel_infer_query::IsNull;

use super::table_data::*;
use super::{SchemaResolverImpl, data_structures::*};

use crate::config::{Filtering, PrintSchema};

use crate::database::InferConnection;
use crate::print_schema::{ColumnSorting, DocConfig};

static RESERVED_NAMES: &[&str] = &["table", "columns", "is_nullable"];

fn is_reserved_name(name: &str) -> bool {
    syn::parse_str::<syn::Ident>(name).is_err()
        || RESERVED_NAMES.contains(&name)
        || (
            // Names ending in an underscore are not considered reserved so that we
            // can always just append an underscore to generate an unreserved name.
            name.starts_with("__") && !name.ends_with('_')
        )
}

fn unmappable_char(c: char) -> bool {
    // Rust identifier names are restricted to [a-zA-Z0-9_].
    !(c.is_ascii_alphanumeric() || c == '_')
}

pub fn replace_unmappable_chars(name: &str) -> Cow<'_, str> {
    for (idx, c) in name.char_indices() {
        if unmappable_char(c) {
            let mut s = name[..idx].to_string();
            let tail = &name[idx..];
            replace_chars(&mut s, tail, false);
            return Cow::Owned(s);
        }
    }
    Cow::Borrowed(name)
}

fn replace_chars(s: &mut String, tail: &str, mut last_was_underscore: bool) {
    for c in tail.chars() {
        if unmappable_char(c) {
            if !last_was_underscore {
                s.push('_');
            }
            last_was_underscore = true;
        } else {
            last_was_underscore = false;
            s.push(c);
        }
    }
}

/// The kind of item a Rust name is derived for, which sets the prefix put before a name that
/// starts with a digit
#[derive(Debug, Clone, Copy)]
pub enum IdentifierKind {
    /// A schema, whose Rust name `table!` also uses as its SQL name, so the only prefix that
    /// keeps it valid is `_`
    Schema,
    Table,
    Column,
    /// A custom type, and the Rust enum generated for it
    #[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
    Type,
    EnumVariant,
}

impl IdentifierKind {
    fn leading_digit_prefix(self) -> &'static str {
        match self {
            IdentifierKind::Schema => "_",
            IdentifierKind::Table => "table_",
            IdentifierKind::Column => "column_",
            #[cfg(any(feature = "postgres", feature = "mysql", feature = "mariadb"))]
            IdentifierKind::Type => "Type",
            IdentifierKind::EnumVariant => "Variant",
        }
    }
}

/// Makes `name` a valid Rust identifier by prefixing it according to its `kind` if it starts with
/// a digit, and appending `_` if it is reserved.
///
/// Names built from SQL names must go through this function after any case conversion as case
/// conversions strip trailing `_`
pub fn make_valid_identifier(name: Cow<'_, str>, kind: IdentifierKind) -> Cow<'_, str> {
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        // Rust identifiers cannot start with a digit
        Cow::Owned(format!("{}{name}", kind.leading_digit_prefix()))
    } else if is_reserved_name(&name) {
        Cow::Owned(format!("{name}_"))
    } else {
        name
    }
}

pub fn rust_name_for_sql_name(
    sql_name: &str,
    kind: IdentifierKind,
    table_name: Option<&TableName>,
) -> String {
    let name = make_valid_identifier(replace_unmappable_chars(sql_name), kind);
    if Some(&name as &str) == table_name.map(|t| t.rust_name.as_str()) {
        format!("{name}_")
    } else {
        name.into_owned()
    }
}

#[tracing::instrument(skip(connection))]
pub fn load_table_names(
    connection: &mut InferConnection,
    schema_name: Option<&str>,
) -> Result<Vec<(SupportedQueryRelationStructures, TableName)>, crate::errors::Error> {
    let tables = match connection {
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(c) => super::sqlite::load_table_names(c, schema_name),
        #[cfg(feature = "postgres")]
        InferConnection::Pg(c) => super::pg::load_table_names(c, schema_name),
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(c) => super::information_schema::load_table_names(c, schema_name),
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(c) => super::information_schema::load_table_names(c, schema_name),
    }?;

    tracing::info!(?tables, "Loaded tables");
    Ok(tables)
}

pub fn filter_column_structure(
    table_names: &[(SupportedQueryRelationStructures, TableName)],
    structure: SupportedQueryRelationStructures,
) -> Vec<TableName> {
    table_names
        .iter()
        .filter_map(|(s, t)| if *s == structure { Some(t) } else { None })
        .cloned()
        .collect()
}

pub fn filter_table_names(
    table_names: &[(SupportedQueryRelationStructures, TableName)],
    table_filter: &Filtering,
    include_views: bool,
) -> Vec<(SupportedQueryRelationStructures, TableName)> {
    table_names
        .iter()
        .filter(|(a, _)| include_views || matches!(a, SupportedQueryRelationStructures::Table))
        .filter(|(_, t)| !table_filter.should_ignore_table(t))
        .cloned()
        .collect::<_>()
}

#[tracing::instrument(skip(conn))]
fn get_table_comment(
    conn: &mut InferConnection,
    table: &TableName,
) -> Result<Option<String>, crate::errors::Error> {
    let table_comment = match *conn {
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(_) => Ok(None),
        #[cfg(feature = "postgres")]
        InferConnection::Pg(ref mut c) => super::pg::get_table_comment(c, table),
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(ref mut c) => super::mysql_like::get_table_comment(c, table),
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(ref mut c) => super::mysql_like::get_table_comment(c, table),
    };
    if let Err(NotFound) = table_comment {
        Err(crate::errors::Error::NoTableFound(table.clone()))
    } else {
        let table_comment = table_comment?;
        tracing::info!(?table_comment, "Load table comments for {table}");
        Ok(table_comment)
    }
}

fn get_column_information(
    conn: &mut InferConnection,
    table: &TableName,
    column_sorting: &ColumnSorting,
    pg_domains_as_custom_types: &[&regex::Regex],
    kind: SupportedQueryRelationStructures,
) -> Result<Vec<ColumnInformation>, crate::errors::Error> {
    #[cfg(not(feature = "postgres"))]
    let _ = pg_domains_as_custom_types;
    #[cfg(not(feature = "sqlite"))]
    let _ = kind;

    let column_info = match *conn {
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(ref mut c) => {
            super::sqlite::get_table_data(c, table, column_sorting, kind)
        }
        #[cfg(feature = "postgres")]
        InferConnection::Pg(ref mut c) => {
            super::pg::get_table_data(c, table, column_sorting, pg_domains_as_custom_types, kind)
        }
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(ref mut c) => {
            super::mysql_like::get_table_data(c, table, column_sorting)
        }
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(ref mut c) => {
            super::mysql_like::get_table_data(c, table, column_sorting)
        }
    };
    if let Err(NotFound) = column_info {
        Err(crate::errors::Error::NoTableFound(table.clone()))
    } else {
        let mut column_info = column_info?;
        if kind != SupportedQueryRelationStructures::Table {
            // we don't support max_length for views yet
            column_info
                .iter_mut()
                .map(|a| {
                    a.max_length = None;
                })
                .for_each(|_| {});
        }
        tracing::info!(?column_info, "Load column information for table {table}");
        Ok(column_info)
    }
}

fn determine_column_type(
    attr: &ColumnInformation,
    conn: &mut InferConnection,
    #[allow(unused_variables)] table: &TableName,
    #[allow(unused_variables)] primary_keys: Option<&[String]>,
    #[allow(unused_variables)] foreign_keys: &HashMap<String, ForeignKeyConstraint>,
    #[allow(unused_variables)] config: &PrintSchema,
) -> Result<ColumnType, crate::errors::Error> {
    match *conn {
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(ref mut conn) => super::sqlite::determine_column_type(
            conn,
            attr,
            table,
            primary_keys,
            foreign_keys,
            config,
        ),
        #[cfg(feature = "postgres")]
        InferConnection::Pg(ref mut conn) => {
            use crate::infer_schema_internals::information_schema::DefaultSchema;

            super::pg::determine_column_type(attr, diesel::pg::Pg::default_schema(conn)?)
        }
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(_) => super::mysql_like::determine_column_type(attr),
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(_) => super::mysql_like::determine_column_type(attr),
    }
}

#[tracing::instrument(skip(conn))]
pub(crate) fn get_primary_keys(
    conn: &mut InferConnection,
    table: &TableName,
) -> Result<Vec<String>, crate::errors::Error> {
    let primary_keys: Vec<String> = match *conn {
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(ref mut c) => super::sqlite::get_primary_keys(c, table),
        #[cfg(feature = "postgres")]
        InferConnection::Pg(ref mut c) => super::information_schema::get_primary_keys(c, table),
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(ref mut c) => super::information_schema::get_primary_keys(c, table),
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(ref mut c) => {
            super::information_schema::get_primary_keys(c, table)
        }
    }?;
    if primary_keys.is_empty() {
        Err(crate::errors::Error::NoPrimaryKeyFound(table.clone()))
    } else {
        tracing::info!(?primary_keys, "Load primary keys for table {table}");
        Ok(primary_keys)
    }
}

#[tracing::instrument(skip(connection))]
pub fn load_foreign_key_constraints(
    connection: &mut InferConnection,
    schema_name: Option<&str>,
) -> Result<Vec<ForeignKeyConstraint>, crate::errors::Error> {
    let constraints = match connection {
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(c) => super::sqlite::load_foreign_key_constraints(c, schema_name),
        #[cfg(feature = "postgres")]
        InferConnection::Pg(c) => {
            super::pg::load_foreign_key_constraints(c, schema_name).map_err(Into::into)
        }
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(c) => {
            super::mysql::load_foreign_key_constraints(c, schema_name).map_err(Into::into)
        }
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(c) => {
            super::mariadb::load_foreign_key_constraints(c, schema_name).map_err(Into::into)
        }
    };

    constraints.map(|mut ct| {
        ct.sort();
        tracing::info!(?ct, "Loaded foreign key constraints");
        ct
    })
}

#[tracing::instrument(skip(connection))]
fn load_column_structure_data(
    connection: &mut InferConnection,
    name: &TableName,
    config: &PrintSchema,
    primary_key: Option<&[String]>,
    kind: SupportedQueryRelationStructures,
) -> Result<(Option<String>, Vec<ColumnDefinition>), crate::errors::Error> {
    // No point in loading table comments if they are not going to be displayed
    let table_comment = match config.with_docs {
        DocConfig::NoDocComments => None,
        DocConfig::OnlyDatabaseComments
        | DocConfig::DatabaseCommentsFallbackToAutoGeneratedDocComment => {
            get_table_comment(connection, name)?
        }
    };

    let foreign_keys = load_foreign_key_constraints(connection, name.schema.as_deref())?
        .into_iter()
        .filter_map(|c| {
            if c.child_table == *name && c.foreign_key_columns.len() == 1 {
                Some((c.foreign_key_columns_rust[0].clone(), c))
            } else {
                None
            }
        })
        .collect();

    let pg_domains_as_custom_types = config
        .pg_domains_as_custom_types
        .iter()
        .map(|regex| regex as &regex::Regex)
        .collect::<Vec<_>>();

    get_column_information(
        connection,
        name,
        &config.column_sorting,
        &pg_domains_as_custom_types,
        kind,
    )?
    .into_iter()
    .map(|c| {
        let ty = determine_column_type(&c, connection, name, primary_key, &foreign_keys, config)?;

        let ColumnInformation {
            column_name,
            comment,
            auto_increment,
            ..
        } = c;
        let rust_name = rust_name_for_sql_name(&column_name, IdentifierKind::Column, Some(name));

        Ok(ColumnDefinition {
            sql_name: column_name,
            ty,
            rust_name,
            comment,
            auto_increment,
        })
    })
    .collect::<Result<_, crate::errors::Error>>()
    .map(|data| (table_comment, data))
}

#[tracing::instrument(skip(connection))]
pub fn load_table_data(
    connection: &mut InferConnection,
    name: TableName,
    config: &PrintSchema,
    kind: SupportedQueryRelationStructures,
) -> Result<TableData, crate::errors::Error> {
    let primary_key = match kind {
        SupportedQueryRelationStructures::Table => get_primary_keys(connection, &name)?,
        SupportedQueryRelationStructures::View
        | SupportedQueryRelationStructures::MaterializedView => Vec::new(),
    };
    let (table_comment, column_data) =
        load_column_structure_data(connection, &name, config, Some(&primary_key), kind)?;
    let primary_key = primary_key
        .iter()
        .map(|k| rust_name_for_sql_name(k, IdentifierKind::Column, Some(&name)))
        .collect::<Vec<_>>();
    Ok(TableData {
        name,
        primary_key,
        column_data,
        comment: table_comment,
    })
}

#[tracing::instrument(skip(resolver))]
pub fn load_view_data(
    resolver: &mut SchemaResolverImpl,
    name: TableName,
    kind: SupportedQueryRelationStructures,
) -> Result<ViewData, crate::errors::Error> {
    let (table_comment, mut column_data) =
        load_column_structure_data(resolver.connection, &name, resolver.config, None, kind)?;
    let sql_definition = load_view_sql_definition(resolver.connection, &name, kind)?;
    if resolver.config.experimental_infer_nullable_for_views {
        tracing::debug!("Infer nullability for view fields");
        let dialect = match resolver.connection {
            #[cfg(feature = "postgres")]
            InferConnection::Pg(_) => diesel_infer_query::Dialect::PostgreSql,
            #[cfg(feature = "sqlite")]
            InferConnection::Sqlite(_) => diesel_infer_query::Dialect::SQLite,
            #[cfg(feature = "mysql")]
            InferConnection::Mysql(_) => diesel_infer_query::Dialect::MySql,
            #[cfg(feature = "mariadb")]
            InferConnection::Mariadb(_) => diesel_infer_query::Dialect::MariaDb,
        };
        match diesel_infer_query::parse_view_def(&sql_definition, dialect) {
            Ok(mut data) => {
                if data
                    .resolve_references(resolver)
                    .map_err(|e| {
                        tracing::debug!(view = %name, ?data, ?e, "Failed to resolve references");
                        e
                    })
                    .is_ok()
                {
                    tracing::debug!(view = %name, ?data, "Inferred data");
                    if data.field_count() == column_data.len() {
                        match data.infer_nullability(resolver) {
                            Ok(nullability) => {
                                for (column_data, is_nullable) in
                                    column_data.iter_mut().zip(nullability)
                                {
                                    tracing::debug!(view = %name, field = %column_data.rust_name, ?is_nullable, "Correct field nullablility");
                                    match is_nullable {
                                        IsNull::IsNullable => column_data.ty.is_nullable = true,
                                        IsNull::NotNullable => column_data.ty.is_nullable = false,
                                        IsNull::Unknown => {}
                                    }
                                }
                            }
                            Err(e) => {
                                tracing::warn!(view = %name, error = %crate::errors::format_error(&e), "Failed to infer nullability for view fields");
                            }
                        }
                    } else {
                        tracing::warn!(view = %name, ?data, ?column_data, "Field count mismatch between what the database returned and what we inferred");
                    }
                }
            }
            Err(e) => {
                tracing::warn!(view = %name, error = %crate::errors::format_error(&e), "Failed to infer nullablity for view fields")
            }
        }
    }
    Ok(ViewData {
        name,
        column_data,
        comment: table_comment,
        sql_definition,
    })
}

fn load_view_sql_definition(
    connection: &mut InferConnection,
    name: &TableName,
    kind: SupportedQueryRelationStructures,
) -> Result<String, crate::errors::Error> {
    #[cfg(not(feature = "postgres"))]
    let _ = kind;

    match connection {
        #[cfg(feature = "postgres")]
        InferConnection::Pg(pg_connection) => Ok(match kind {
            SupportedQueryRelationStructures::MaterializedView => {
                super::pg::load_materialized_view_sql_definition(pg_connection, name)?
            }
            _ => super::information_schema::load_view_sql_definition(pg_connection, name)?,
        }),
        #[cfg(feature = "sqlite")]
        InferConnection::Sqlite(sqlite_connection) => {
            super::sqlite::load_view_sql_definition(sqlite_connection, name)
        }
        #[cfg(feature = "mysql")]
        InferConnection::Mysql(mysql_connection) => Ok(
            super::information_schema::load_view_sql_definition(mysql_connection, name)?,
        ),
        #[cfg(feature = "mariadb")]
        InferConnection::Mariadb(mariadb_connection) => Ok(
            super::information_schema::load_view_sql_definition(mariadb_connection, name)?,
        ),
    }
}
