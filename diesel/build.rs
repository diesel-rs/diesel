fn main() {
    println!("cargo::rustc-check-cfg=cfg(mariadbbuild)");
    println!("cargo::rerun-if-changed=build.rs");
    match std::env::var("DEP_MYSQLCLIENT_LIBMARIADB") {
        Ok(a) if a == "1" => {
            println!("Mariadb is found");
            println!("cargo::rustc-cfg=mariadbbuild");
        }
        Ok(a) if a == "0" => {
            println!("Mysql is found");
        }
        Ok(_) | Err(_) => {
            if std::env::var("CARGO_FEATURE_MYSQL").is_ok()
                || std::env::var("CARGO_FEATURE_MARIADB").is_ok()
            {
                //Could be changed to a panic if build fails between dependencies
                println!(
                    "cargo::warning=Cannot determine libmariadb/libmysql version, default to Mysql. Please update to a newer mysqlclient-sys version."
                )
            }
        }
    }
}
