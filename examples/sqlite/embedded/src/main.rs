#![allow(warnings)]
#![no_std]
#![no_main]
extern crate alloc;
extern crate tinyrlibc;

use alloc::string::String;
use esp_backtrace as _;
use esp_hal::delay::Delay;
use log::info;

use core::ffi::{c_char, c_int, c_void};

esp_bootloader_esp_idf::esp_app_desc!();

use diesel::connection::SimpleConnection;
use diesel::prelude::*;

table! {
    users {
        id -> Integer,
        name -> Text,
    }
}

struct EmbeddedVfs;

impl rsqlite_vfs::OsCallback for EmbeddedVfs {
    fn sleep(&self, _: core::time::Duration) {
        unimplemented!("Not called by the demo")
    }
    fn random(&self, _: &mut [u8]) -> usize {
        unimplemented!("Not called by the demo")
    }
    fn epoch_timestamp_in_ms(&self) -> rsqlite_vfs::VfsResult<i64> {
        unimplemented!("Not called by the demo")
    }
}

#[unsafe(no_mangle)]
extern "C" fn sqlite3_os_init() -> core::ffi::c_int {
    info!("Register a basic memory VFS implementation");
    unsafe {
        rsqlite_vfs::memvfs::install(EmbeddedVfs, true).unwrap();
    }
    libsqlite3_sys::SQLITE_OK
}

#[esp_hal::main]
fn main() -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(esp_hal::clock::CpuClock::max());
    let peripherals = esp_hal::init(config);
    esp_log::init_uart!(peripherals);

    info!("Firmware starting");

    esp_alloc::heap_allocator!(size: 100 * 1024);
    info!("Before sqlite");
    let mut conn = SqliteConnection::establish(":memory:").unwrap();
    conn.set_instrumentation(|event: diesel::connection::InstrumentationEvent<'_>| {
        info!("Execute query: {event:?}")
    });

    conn.batch_execute("CREATE TABLE users(id INTEGER NOT NULL PRIMARY KEY, name TEXT NOT NULL)")
        .unwrap();

    diesel::insert_into(users::table)
        .values([users::name.eq("John"), users::name.eq("Jane")])
        .execute(&mut conn)
        .unwrap();

    let users_dynamic = diesel_dynamic_schema::table("users");
    let dynamic_id = users_dynamic.column::<diesel::sql_types::Integer, _>("id");
    let dynamic_name = users_dynamic.column::<diesel::sql_types::Text, _>("name");

    let delay = Delay::new();
    loop {
        let data = users::table
            .filter(users::name.eq("Jane"))
            .first::<(i32, String)>(&mut conn)
            .unwrap();
        let dynamic_data = users_dynamic
            .select((dynamic_id, dynamic_name))
            .filter(dynamic_name.eq("Jane"))
            .first::<(i32, String)>(&mut conn)
            .unwrap();
        info!("----");
        info!("Query data:");
        info!("Loaded user data: {} -> {}", data.0, data.1);
        info!(
            "Loaded dynamic user data: {} -> {}",
            dynamic_data.0, dynamic_data.1
        );
        info!("---");
        delay.delay_millis(500);
    }
}
