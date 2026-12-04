use super::derive;

use super::expand_with;

#[test]
pub(crate) fn sql_type_1() {
    let input = if cfg!(feature = "postgres") {
        quote::quote! {#[diesel(postgres_type(oid = 42, array_oid = 142))]}
    } else if cfg!(feature = "sqlite") {
        quote::quote! {#[diesel(sqlite_type(name = "Integer"))]}
    } else if cfg!(feature = "mysql") {
        quote::quote! {#[diesel(mysql_type(name = "Long"))]}
    } else if cfg!(feature = "mariadb") {
        quote::quote! {#[diesel(mariadb_type(name = "Long"))]}
    } else {
        unreachable!("At least one feature must be enabled");
    };

    let input = quote::quote! {
        #input
        struct Integer;
    };

    let name = if cfg!(feature = "postgres") {
        "sql_type_1 (postgres)"
    } else if cfg!(feature = "sqlite") {
        "sql_type_1 (sqlite)"
    } else if cfg!(feature = "mysql") {
        "sql_type_1 (mysql)"
    } else if cfg!(feature = "mariadb") {
        "sql_type_1 (mariadb)"
    } else {
        unreachable!("At least one feature must be enabled")
    };

    expand_with(
        &crate::derive_sql_type_inner as &dyn Fn(_) -> _,
        input,
        derive(syn::parse_quote!(#[derive(SqlType)])),
        name,
    );
}

#[test]
pub(crate) fn sql_type_enum() {
    let input = if cfg!(feature = "postgres") {
        quote::quote! {#[diesel(postgres_type(oid = 42, array_oid = 142))]}
    } else if cfg!(feature = "sqlite") {
        quote::quote! {#[diesel(sqlite_type(name = "Integer"))]}
    } else if cfg!(feature = "mysql") {
        quote::quote! {#[diesel(mysql_type(name = "Long"))]}
    } else if cfg!(feature = "mariadb") {
        quote::quote! {#[diesel(mariadb_type(name = "Long"))]}
    } else {
        unreachable!("At least one feature must be enabled");
    };

    let input = quote::quote! {
        #input
        #[diesel(enum_type)]
        struct Integer;
    };

    let name = if cfg!(feature = "postgres") {
        "sql_type_enum (postgres)"
    } else if cfg!(feature = "sqlite") {
        "sql_type_enum (sqlite)"
    } else if cfg!(feature = "mysql") {
        "sql_type_enum (mysql)"
    } else if cfg!(feature = "mariadb") {
        "sql_type_enum (mariadb)"
    } else {
        unreachable!("At least one feature must be enabled")
    };

    expand_with(
        &crate::derive_sql_type_inner as &dyn Fn(_) -> _,
        input,
        derive(syn::parse_quote!(#[derive(SqlType)])),
        name,
    );
}

#[test]
fn sql_type_fixed_name_keeps_fixed_metadata() {
    let output = crate::sql_type::derive(syn::parse_quote! {
        #[diesel(postgres_type(oid = 18, array_oid = 1002, name = "char"))]
        struct Character;
    })
    .unwrap()
    .to_string();

    assert!(
        output.contains(
            &quote::quote! {
                impl diesel::sql_types::PgTypeName for Character
            }
            .to_string()
        )
    );
    assert!(
        output.contains(
            &quote::quote! {
                output.push_identifier("char")
            }
            .to_string()
        )
    );
    assert!(
        output.contains(
            &quote::quote! {
                diesel::pg::PgTypeMetadata::new(18, 1002)
            }
            .to_string()
        )
    );
    assert!(!output.contains("lookup_type"));
}

#[test]
fn sql_type_lookup_name_quotes_schema_separately() {
    let output = crate::sql_type::derive(syn::parse_quote! {
        #[diesel(postgres_type(name = "custom", schema = "types"))]
        struct Custom;
    })
    .unwrap()
    .to_string();

    assert!(
        output.contains(
            &quote::quote! {
                output.push_identifier("types")?;
                output.push_sql(".");
                output.push_identifier("custom")
            }
            .to_string()
        )
    );
    assert!(
        output.contains(
            &quote::quote! {
                lookup.lookup_type("custom", Some("types"))
            }
            .to_string()
        )
    );
}

#[test]
fn sql_type_oid_only_has_no_type_name() {
    let output = crate::sql_type::derive(syn::parse_quote! {
        #[diesel(postgres_type(oid = 18, array_oid = 1002))]
        struct Character;
    })
    .unwrap()
    .to_string();

    assert!(!output.contains("PgTypeName"));
    assert!(output.contains("PgTypeMetadata"));
}
