use syn::parse::{Parse, ParseStream, Result};
use syn::punctuated::Punctuated;
use syn::token::Comma;
use syn::{Ident, LitInt, LitStr};

use crate::notes::{POSTGRES_TYPE_NOTE, POSTGRES_TYPE_NOTE_ID};
use crate::util::{parse_eq, unknown_attribute};

enum Attr {
    Oid(Ident, LitInt),
    ArrayOid(Ident, LitInt),
    Name(Ident, LitStr),
    Schema(Ident, LitStr),
}

impl Parse for Attr {
    fn parse(input: ParseStream) -> Result<Self> {
        let name: Ident = input.parse()?;
        let name_str = name.to_string();

        match &*name_str {
            "oid" => Ok(Attr::Oid(name, parse_eq(input, POSTGRES_TYPE_NOTE_ID)?)),
            "array_oid" => Ok(Attr::ArrayOid(
                name,
                parse_eq(input, POSTGRES_TYPE_NOTE_ID)?,
            )),
            "name" => Ok(Attr::Name(name, parse_eq(input, POSTGRES_TYPE_NOTE)?)),
            "schema" => Ok(Attr::Schema(name, parse_eq(input, POSTGRES_TYPE_NOTE)?)),

            _ => Err(unknown_attribute(
                &name,
                &["oid", "array_oid", "name", "schema"],
            )),
        }
    }
}

pub enum PostgresType {
    Fixed(LitInt, LitInt, Option<LitStr>),
    Lookup(LitStr, Option<LitStr>),
}

impl Parse for PostgresType {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut oid = None;
        let mut array_oid = None;
        let mut name = None;
        let mut schema = None;

        for attr in Punctuated::<Attr, Comma>::parse_terminated(input)? {
            match attr {
                Attr::Oid(ident, value) => oid = Some((ident, value)),
                Attr::ArrayOid(ident, value) => array_oid = Some((ident, value)),
                Attr::Name(ident, value) => name = Some((ident, value)),
                Attr::Schema(ident, value) => schema = Some((ident, value)),
            }
        }

        Self::validate_and_build(input, oid, array_oid, name, schema)
    }
}

impl PostgresType {
    pub fn validate_and_build(
        input: ParseStream,
        oid: Option<(Ident, LitInt)>,
        array_oid: Option<(Ident, LitInt)>,
        name: Option<(Ident, LitStr)>,
        schema: Option<(Ident, LitStr)>,
    ) -> Result<Self> {
        let help = format!(
            "the correct format looks like either `#[diesel({POSTGRES_TYPE_NOTE})]` or `#[diesel({POSTGRES_TYPE_NOTE_ID})]`"
        );

        if let Some((_, oid)) = oid {
            if let Some((schema, _)) = schema {
                return Err(syn::Error::new(
                    schema.span(),
                    format!("unexpected `schema` when `oid` is present\nhelp: {help}"),
                ));
            }
            let Some((_, array_oid)) = array_oid else {
                return Err(syn::Error::new(
                    input.span(),
                    format!(
                        "expected `oid` and `array_oid` attribute or `name` attribute\nhelp: {help}"
                    ),
                ));
            };
            Ok(PostgresType::Fixed(
                oid,
                array_oid,
                name.map(|(_, name)| name),
            ))
        } else if let Some((_, name)) = name {
            if let Some((array_oid, _)) = array_oid {
                Err(syn::Error::new(
                    array_oid.span(),
                    format!("expected `oid` beside `array_oid`\nhelp: {help}"),
                ))
            } else {
                Ok(PostgresType::Lookup(name, schema.map(|s| s.1)))
            }
        } else if let Some((schema, lit)) = schema {
            Err(syn::Error::new(
                schema.span(),
                format!(
                    "expected `name` to be also present\n\
                     help: make sure `name` is present, `#[diesel(postgres_type(name = \"...\", schema = \"{}\"))]`",
                    lit.value()
                ),
            ))
        } else {
            Err(syn::Error::new(
                input.span(),
                format!(
                    "expected `oid` and `array_oid` attribute or `name` attribute\nhelp: {help}"
                ),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PostgresType;

    #[test]
    fn fixed_type_preserves_its_name_and_oids() {
        let parsed =
            syn::parse_str::<PostgresType>(r#"name = "char", oid = 18, array_oid = 1002"#).unwrap();
        let PostgresType::Fixed(oid, array_oid, Some(name)) = parsed else {
            panic!("expected fixed metadata");
        };
        assert_eq!(oid.base10_parse::<u32>().unwrap(), 18);
        assert_eq!(array_oid.base10_parse::<u32>().unwrap(), 1002);
        assert_eq!(name.value(), "char");
    }

    #[test]
    fn fixed_type_without_name_remains_supported() {
        assert!(matches!(
            syn::parse_str::<PostgresType>("oid = 18, array_oid = 1002").unwrap(),
            PostgresType::Fixed(_, _, None)
        ));
    }

    #[test]
    fn named_type_preserves_its_schema() {
        let parsed =
            syn::parse_str::<PostgresType>(r#"name = "custom", schema = "types""#).unwrap();
        let PostgresType::Lookup(name, Some(schema)) = parsed else {
            panic!("expected metadata lookup");
        };
        assert_eq!(name.value(), "custom");
        assert_eq!(schema.value(), "types");
    }

    #[test]
    fn fixed_type_requires_both_oids_and_rejects_schema() {
        for attributes in [
            r#"name = "char", oid = 18"#,
            r#"name = "char", array_oid = 1002"#,
            r#"name = "char", oid = 18, array_oid = 1002, schema = "types""#,
        ] {
            assert!(syn::parse_str::<PostgresType>(attributes).is_err());
        }
    }
}
