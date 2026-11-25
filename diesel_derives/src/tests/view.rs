use super::FunctionMacro;
use super::expand_with;

#[test]
pub(crate) fn view_1() {
    let input = quote::quote! {
        view {
            id -> Integer,
            name -> Text,
        }
    };
    let name = if cfg!(feature = "postgres") {
        "view_1 (postgres)"
    } else {
        "view_1"
    };

    expand_with(
        &crate::view_proc_inner as &dyn Fn(_) -> _,
        input,
        FunctionMacro(syn::parse_quote!(view)),
        name,
    );
}

#[test]
fn user_relation_marker() {
    let user = crate::view_proc_inner(quote::quote! {
        user_rows { value -> Integer, }
    })
    .to_string();
    let builtin = crate::view_proc_inner(quote::quote! {
        #[__diesel_builtin_view]
        builtin_rows { value -> Integer, }
    })
    .to_string();
    assert!(user.contains("UserQuerySource"));
    assert!(!builtin.contains("UserQuerySource"));
    assert!(!builtin.contains("__diesel_builtin_view"));
}
