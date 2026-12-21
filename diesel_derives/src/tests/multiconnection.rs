#[cfg(all(
    feature = "r2d2",
    feature = "chrono",
    feature = "time",
    feature = "jiff"
))]
#[test]
pub(crate) fn multiconnection_1() {
    let input = quote::quote! {
        enum DbConnection {
            Pg(PgConnection),
            Sqlite(diesel::SqliteConnection),
        }
    };

    super::expand_with(
        &crate::derive_multiconnection_inner as &dyn Fn(_) -> _,
        input,
        super::derive(syn::parse_quote!(#[derive(MultiConnection)])),
        "multiconnection_1",
    );
}

#[cfg(all(
    feature = "r2d2",
    feature = "chrono",
    feature = "time",
    feature = "jiff"
))]
#[test]
pub(crate) fn multiconnection_2() {
    let input = quote::quote! {
        #[diesel_async]
        enum DbConnection {
            Pg(diesel_async::AsyncPgConnection),
            Sqlite(diesel_async::AsyncMysqlConnection),
        }
    };

    super::expand_with(
        &crate::derive_multiconnection_inner as &dyn Fn(_) -> _,
        input,
        super::derive(syn::parse_quote!(#[derive(MultiConnection)])),
        "multiconnection_2",
    );
}

#[test]
fn multiconnection_invalid_input_is_an_error_not_a_panic() {
    for (input, msg) in [
        (
            quote::quote! { enum Db { A(X, Y) } },
            "Only enums with one field per variant are supported",
        ),
        (
            quote::quote! { enum Db { A { x: X } } },
            "Only enums with one field per variant are supported",
        ),
        (
            quote::quote! { struct Db(X); },
            "Only enums are supported as multiconnection type",
        ),
    ] {
        let out = crate::derive_multiconnection_inner(input).to_string();
        assert!(out.contains("compile_error"), "{out}");
        assert!(out.contains(msg), "{out}");
    }
}
