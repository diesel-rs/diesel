use std::borrow::Cow;

use diesel::dsl::sql;
use diesel::mariadb::{Mariadb, MariadbConnection};
use diesel::sql_types::{Nullable, Text};
use diesel::*;

use super::data_structures::*;
use super::information_schema::DefaultSchema;
use super::table_data::TableName;
use crate::infer_schema_internals::mysql_like::{column_query, information_schema, null_if_text};
use crate::print_schema::ColumnSorting;

/// Even though this is using `information_schema`, Mariadb needs non-ANSI columns
/// in order to do this.
pub fn load_foreign_key_constraints(
    connection: &mut MariadbConnection,
    schema_name: Option<&str>,
) -> QueryResult<Vec<ForeignKeyConstraint>> {
    use super::mysql_like::information_schema::key_column_usage as kcu;
    use super::mysql_like::information_schema::table_constraints as tc;

    let default_schema = Mariadb::default_schema(connection)?;
    let schema_name = match schema_name {
        Some(name) => name,
        None => &default_schema,
    };

    let rows = tc::table
        .filter(tc::constraint_type.eq("FOREIGN KEY"))
        .filter(tc::table_schema.eq(schema_name))
        .filter(kcu::referenced_column_name.is_not_null())
        .inner_join(
            kcu::table.on(tc::constraint_schema
                .eq(kcu::constraint_schema)
                .and(tc::constraint_name.eq(kcu::constraint_name))
                .and(kcu::table_name.eq(tc::table_name))),
        )
        .select((
            (kcu::table_name, kcu::table_schema),
            (kcu::referenced_table_name, kcu::referenced_table_schema),
            kcu::column_name,
            kcu::referenced_column_name,
            kcu::constraint_name,
        ))
        .load::<(TableName, TableName, String, String, String)>(connection)?;

    Ok(super::mysql_like::group_foreign_key_constraints(
        rows,
        &default_schema,
    ))
}

pub fn get_table_data(
    conn: &mut MariadbConnection,
    table: &TableName,
    column_sorting: &ColumnSorting,
) -> QueryResult<Vec<ColumnInformation>> {
    use information_schema::check_constraints::dsl::{
        check_clause, check_constraints, constraint_name, constraint_schema,
        table_name as cc_table_name,
    };
    use information_schema::columns::dsl::*;

    let schema_name = match table.schema {
        Some(ref name) => Cow::Borrowed(name),
        None => Cow::Owned(Mariadb::default_schema(conn)?),
    };

    let query = column_query::query(&table.sql_name, &schema_name)
        .left_join(
            check_constraints.on(cc_table_name
                .eq(table_name)
                .and(constraint_schema.eq(table_schema))
                .and(constraint_name.eq(column_name))),
        )
        .select((
            (
                column_name,
                column_type,
                None::<String>.into_sql::<Nullable<Text>>(),
                __is_nullable,
                character_maximum_length,
                // MySQL comments are not nullable and are empty strings if not set
                null_if_text(column_comment, ""),
                extra,
            ),
            check_clause
                .assume_not_null()
                .is_not_null()
                .and(check_clause.assume_not_null().eq(sql::<Text>(
                    "CONCAT('json_valid(`',`columns`.`column_name`,'`)')",
                ))),
        ));
    let table_columns = match column_sorting {
        ColumnSorting::OrdinalPosition => query
            .order(ordinal_position)
            .load::<(ColumnInformation, bool)>(conn),
        ColumnSorting::Name => query
            .order(column_name)
            .load::<(ColumnInformation, bool)>(conn),
    }?;
    let table_columns = table_columns
        .into_iter()
        .map(|(mut c, is_json)| {
            if c.max_length.is_some() && !c.type_name.contains('(') {
                // Mysql returns something in character_maximum_length regardless
                // of whether it's specified at field creation time
                // In addition there is typically a shared limitation at row level,
                // so it's typically not even the real max.
                // This basically means no max.
                // https://dev.mysql.com/doc/refman/8.0/en/column-count-limit.html
                // https://chartio.com/resources/tutorials/understanding-strorage-sizes-for-mysql-text-data-types/
                c.max_length = None;
            }
            if is_json && c.type_name == "longtext" {
                c.type_name = "json".to_owned();
            }
            c
        })
        .collect();
    Ok(table_columns)
}

#[cfg(test)]
use super::mysql_like::{
    determine_column_type, determine_type_name, determine_unsigned, get_enum_variants,
    get_table_comment,
};

#[test]
fn values_which_already_map_to_type_are_returned_unchanged() {
    assert_eq!("text", determine_type_name("text").unwrap());
    assert_eq!("integer", determine_type_name("integer").unwrap());
    assert_eq!("biginteger", determine_type_name("biginteger").unwrap());
}

#[test]
fn trailing_parenthesis_are_stripped() {
    assert_eq!("varchar", determine_type_name("varchar(255)").unwrap());
    assert_eq!("decimal", determine_type_name("decimal(10, 2)").unwrap());
    assert_eq!("float", determine_type_name("float(1)").unwrap());
}

#[test]
fn tinyint_is_bool_if_limit_1() {
    assert_eq!("bool", determine_type_name("tinyint(1)").unwrap());
    assert_eq!("tinyint", determine_type_name("tinyint(2)").unwrap());
}

#[test]
fn int_is_treated_as_integer() {
    assert_eq!("integer", determine_type_name("int").unwrap());
    assert_eq!("integer", determine_type_name("int(11)").unwrap());
}

#[test]
fn unsigned_types_are_supported() {
    assert!(determine_unsigned("float unsigned"));
    assert!(determine_unsigned("UNSIGNED INT"));
    assert!(determine_unsigned("unsigned bigint"));
    assert!(!determine_unsigned("bigint"));
    assert!(!determine_unsigned("FLOAT"));
    assert_eq!("float", determine_type_name("float unsigned").unwrap());
    assert_eq!("int", determine_type_name("UNSIGNED INT").unwrap());
    assert_eq!("bigint", determine_type_name("unsigned bigint").unwrap());
}

#[test]
fn types_with_space_are_not_supported() {
    assert!(determine_type_name("lol wat").is_err());
}

#[cfg(test)]
mod test {
    extern crate dotenvy;

    use self::dotenvy::dotenv;
    use super::*;
    use std::env;

    fn connection() -> MariadbConnection {
        dotenv().ok();

        let connection_url = env::var("MARIADB_DATABASE_URL")
            .or_else(|_| env::var("DATABASE_URL"))
            .expect("DATABASE_URL must be set in order to run tests");
        let mut connection = MariadbConnection::establish(&connection_url).unwrap();
        connection.begin_test_transaction().unwrap();
        connection
    }

    #[test]
    fn get_table_data_loads_column_information() {
        let mut connection = connection();

        diesel::sql_query("DROP TABLE IF EXISTS table_1")
            .execute(&mut connection)
            .unwrap();
        // uses VARCHAR(255) as the type because SERIAL returned bigint on most platforms and bigint(20) on MacOS
        diesel::sql_query(
            "CREATE TABLE table_1 \
            (id VARCHAR(255) PRIMARY KEY COMMENT 'column comment') \
            COMMENT 'table comment'",
        )
        .execute(&mut connection)
        .unwrap();
        diesel::sql_query("DROP TABLE IF EXISTS table_2")
            .execute(&mut connection)
            .unwrap();
        diesel::sql_query("CREATE TABLE table_2 (id VARCHAR(255) PRIMARY KEY)")
            .execute(&mut connection)
            .unwrap();

        let db = diesel::select(diesel::dsl::sql::<diesel::sql_types::Text>("DATABASE()"))
            .get_result::<String>(&mut connection)
            .unwrap();

        let table_1 = TableName::new("table_1", &db);
        let table_2 = TableName::new("table_2", &db);

        let id_with_comment = ColumnInformation::new(
            "id",
            "varchar(255)",
            None,
            0,
            false,
            Some(255),
            Some("column comment".to_string()),
            false,
        );
        let id_without_comment =
            ColumnInformation::new("id", "varchar(255)", None, 0, false, Some(255), None, false);
        assert_eq!(
            Ok(vec![id_with_comment]),
            get_table_data(&mut connection, &table_1, &ColumnSorting::OrdinalPosition)
        );
        assert_eq!(
            Ok(vec![id_without_comment]),
            get_table_data(&mut connection, &table_2, &ColumnSorting::OrdinalPosition)
        );
    }

    #[test]
    fn gets_table_comment() {
        let mut connection = connection();

        diesel::sql_query("DROP TABLE IF EXISTS table_1")
            .execute(&mut connection)
            .unwrap();
        diesel::sql_query("CREATE TABLE table_1 (id SERIAL PRIMARY KEY) COMMENT 'table comment'")
            .execute(&mut connection)
            .unwrap();
        diesel::sql_query("DROP TABLE IF EXISTS table_2")
            .execute(&mut connection)
            .unwrap();
        diesel::sql_query("CREATE TABLE table_2 (id SERIAL PRIMARY KEY)")
            .execute(&mut connection)
            .unwrap();
        let db = diesel::select(diesel::dsl::sql::<diesel::sql_types::Text>("DATABASE()"))
            .get_result::<String>(&mut connection)
            .unwrap();

        let table_1 = TableName::new("table_1", &db);
        let table_2 = TableName::new("table_2", &db);
        assert_eq!(
            Ok(Some("table comment".to_string())),
            get_table_comment(&mut connection, &table_1)
        );
        assert_eq!(Ok(None), get_table_comment(&mut connection, &table_2));
    }

    #[test]
    fn get_enum_variants() {
        let mut connection = connection();
        diesel::sql_query("DROP TABLE IF EXISTS enum_tests")
            .execute(&mut connection)
            .unwrap();
        diesel::sql_query(
            "CREATE TABLE enum_tests(enum_a ENUM('a', 'b'), enum_b ENUM ('a'   ,'b''c'), no_enum INTEGER)",
        )
        .execute(&mut connection)
        .unwrap();
        let table = TableName {
            sql_name: "enum_tests".into(),
            rust_name: "enum_tests".into(),
            schema: None,
            rust_schema: None,
        };
        let table_data =
            get_table_data(&mut connection, &table, &ColumnSorting::OrdinalPosition).unwrap();

        let [a, b, c] = table_data.as_slice() else {
            unreachable!()
        };
        assert_eq!(a.column_name, "enum_a");
        assert_eq!(b.column_name, "enum_b");
        assert_eq!(c.column_name, "no_enum");

        let a = determine_column_type(a).unwrap();
        let b = determine_column_type(b).unwrap();
        let c = determine_column_type(c).unwrap();
        assert_eq!(a.unmodified_type, "enum('a','b')");
        assert_eq!(b.unmodified_type, "enum('a','b''c')");
        // mysql returns a slightly different type name than mariadb
        assert!(
            c.unmodified_type.starts_with("int"),
            "Unexpected type `{}`, expected a integer",
            c.unmodified_type
        );

        let enum_variants_a = super::get_enum_variants(&a).unwrap();
        assert_eq!(
            enum_variants_a,
            [
                EnumVariant {
                    order: 0,
                    sql_name: "a".into()
                },
                EnumVariant {
                    order: 1,
                    sql_name: "b".into()
                }
            ]
        );
        let enum_variants_b = super::get_enum_variants(&b).unwrap();
        assert_eq!(
            enum_variants_b,
            [
                EnumVariant {
                    order: 0,
                    sql_name: "a".into()
                },
                EnumVariant {
                    order: 1,
                    sql_name: "b'c".into()
                }
            ]
        );
        let enum_variants_c = super::get_enum_variants(&c);
        assert!(enum_variants_c.is_none());
    }

    #[test]
    fn foreign_keys_reusing_a_constraint_name_stay_separate() {
        let mut connection = connection();
        // Foreign key names are unique per database before MariaDB 12.1.1 (MDEV-28933), so the
        // second child below cannot reuse the first child's constraint name.
        if connection.version().unwrap() < diesel::connection::DatabaseVersion::new(12, 1, 1) {
            return;
        }

        for table in ["fk_dup_child_a", "fk_dup_child_b", "fk_dup_parent"] {
            diesel::sql_query(format!("DROP TABLE IF EXISTS {table}"))
                .execute(&mut connection)
                .unwrap();
        }
        diesel::sql_query("CREATE TABLE fk_dup_parent (id INT PRIMARY KEY)")
            .execute(&mut connection)
            .unwrap();
        diesel::sql_query(
            "CREATE TABLE fk_dup_child_a (id INT PRIMARY KEY, parent_id INT, \
             CONSTRAINT fk_dup FOREIGN KEY (parent_id) REFERENCES fk_dup_parent (id))",
        )
        .execute(&mut connection)
        .unwrap();
        diesel::sql_query(
            "CREATE TABLE fk_dup_child_b (id INT PRIMARY KEY, parent_id INT, \
             CONSTRAINT fk_dup FOREIGN KEY (parent_id) REFERENCES fk_dup_parent (id))",
        )
        .execute(&mut connection)
        .unwrap();

        let mut constraints = load_foreign_key_constraints(&mut connection, None)
            .unwrap()
            .into_iter()
            .filter(|fk| fk.parent_table.sql_name == "fk_dup_parent")
            .collect::<Vec<_>>();
        constraints.sort_by(|a, b| a.child_table.sql_name.cmp(&b.child_table.sql_name));

        let children = constraints
            .iter()
            .map(|fk| fk.child_table.sql_name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(children, ["fk_dup_child_a", "fk_dup_child_b"]);
        for fk in &constraints {
            assert_eq!(fk.foreign_key_columns, ["parent_id"]);
            assert_eq!(fk.primary_key_columns, ["id"]);
        }
    }
}
