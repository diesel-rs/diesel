#![allow(unsafe_code)] // module uses ffi
#![deny(clippy::incompatible_msrv)]
use alloc::ffi::CString;
use cfg_if;
use core::ffi as libc;
use core::ffi::CStr;
use core::ptr::{self, NonNull};
use mysqlclient_sys as ffi;
use std::sync::Once;

use super::error_information::{MysqlLikeErrorInformation, sqlstate_from_ptr};
use super::statement_cache::PrepareForCache;
use super::stmt::Statement;
use super::url::ConnectionOptions;
use crate::mysql_like::{MysqlLikeBackend, MysqlType};
use crate::result::{ConnectionError, ConnectionResult, QueryResult, SqlState};

pub(super) struct RawConnection(NonNull<ffi::MYSQL>);

// old versions of mysqlclient do not expose
// ffi::FALSE, so we need to have our own compatibility
// wrapper here
//
// Depending on the bindings version ffi::my_bool
// might be an actual bool or a i8. For the former
// case `default()` corresponds to `false` for the later
// to `0` which is both interpreted as false
#[inline(always)]
pub(super) fn ffi_false() -> ffi::my_bool {
    Default::default()
}

impl RawConnection {
    pub(super) fn new() -> Self {
        perform_thread_unsafe_library_initialization();
        let raw_connection = unsafe { ffi::mysql_init(ptr::null_mut()) };
        // We're trusting https://dev.mysql.com/doc/refman/5.7/en/mysql-init.html
        // that null return always means OOM
        let raw_connection =
            NonNull::new(raw_connection).expect("Insufficient memory to allocate connection");
        let result = RawConnection(raw_connection);

        // This is only non-zero for unrecognized options, which should never happen.
        let charset_result = unsafe {
            ffi::mysql_options(
                result.0.as_ptr(),
                ffi::mysql_option::MYSQL_SET_CHARSET_NAME,
                c"utf8mb4".as_ptr() as *const libc::c_void,
            )
        };
        assert_eq!(
            0, charset_result,
            "MYSQL_SET_CHARSET_NAME was not \
             recognized as an option by MySQL. This should never \
             happen."
        );

        result
    }

    pub(super) fn connect(&self, connection_options: &ConnectionOptions) -> ConnectionResult<()> {
        let host = connection_options.host();
        let user = connection_options.user();
        let password = connection_options.password();
        let database = connection_options.database();
        let port = connection_options.port();
        let unix_socket = connection_options.unix_socket();
        let client_flags = connection_options.client_flags();
        let local_infile = connection_options.local_infile();

        if let Some(ssl_mode) = connection_options.ssl_mode() {
            self.set_ssl_mode(ssl_mode)
        }
        if let Some(ssl_ca) = connection_options.ssl_ca() {
            self.set_ssl_ca(ssl_ca)
        }
        if let Some(ssl_cert) = connection_options.ssl_cert() {
            self.set_ssl_cert(ssl_cert)
        }
        if let Some(ssl_key) = connection_options.ssl_key() {
            self.set_ssl_key(ssl_key)
        }
        if let Some(local_infile) = local_infile {
            self.set_local_infile(local_infile)
        }

        unsafe {
            // Make sure you don't use the fake one!
            ffi::mysql_real_connect(
                self.0.as_ptr(),
                host.map(CStr::as_ptr).unwrap_or_else(ptr::null),
                user.as_ptr(),
                password.map(CStr::as_ptr).unwrap_or_else(ptr::null),
                database.map(CStr::as_ptr).unwrap_or_else(ptr::null),
                u32::from(port.unwrap_or(0)),
                unix_socket.map(CStr::as_ptr).unwrap_or_else(ptr::null),
                client_flags.bits().into(),
            )
        };

        let last_error_message = self.last_error_message();
        if last_error_message.is_empty() {
            let v = true as u32;
            let v_ptr: *const u32 = &v;
            // make sure to explicitly require the client to report data truncation
            unsafe {
                ffi::mysql_options(
                    self.0.as_ptr(),
                    ffi::mysql_option::MYSQL_REPORT_DATA_TRUNCATION,
                    v_ptr as *const libc::c_void,
                );
            }
            Ok(())
        } else {
            Err(ConnectionError::BadConnection(last_error_message))
        }
    }

    pub(super) fn last_error_message(&self) -> String {
        unsafe { CStr::from_ptr(ffi::mysql_error(self.0.as_ptr())) }
            .to_string_lossy()
            .into_owned()
    }

    fn last_error_sqlstate(&self) -> Option<SqlState> {
        // SAFETY: `self.0` is the live handle owned by `self`.
        let sqlstate = unsafe { ffi::mysql_sqlstate(self.0.as_ptr()) };
        // SAFETY: the result is null or the NUL terminated SQLSTATE stored on the
        // handle, which no call changes while `self` is borrowed here.
        unsafe { sqlstate_from_ptr(sqlstate) }
    }

    pub(super) fn server_info(&self) -> Option<&CStr> {
        // SAFETY: `self.0` is the live handle owned by `self`, and the call only reads it.
        let info = unsafe { ffi::mysql_get_server_info(self.0.as_ptr()) };
        // SAFETY: a non-null result is the NUL-terminated version string stored on the
        // handle, which only a reconnect, never enabled by diesel, or `mysql_close` in
        // `Drop` replaces, so it stays valid and unchanged while `self` is borrowed.
        (!info.is_null()).then(|| unsafe { CStr::from_ptr(info) })
    }

    pub(super) fn execute(&self, query: &str) -> QueryResult<()> {
        use crate::result::Error::InvalidCString;

        let query = CString::new(query).map_err(InvalidCString)?;
        unsafe {
            // Make sure you don't use the fake one!
            ffi::mysql_real_query(
                self.0.as_ptr(),
                query.as_ptr() as *const libc::c_char,
                query.count_bytes() as libc::c_ulong,
            );
        }
        self.did_an_error_occur()?;
        self.flush_pending_results()?;
        Ok(())
    }

    pub(super) fn enable_multi_statements<T, F>(&self, f: F) -> QueryResult<T>
    where
        F: FnOnce() -> QueryResult<T>,
    {
        unsafe {
            ffi::mysql_set_server_option(
                self.0.as_ptr(),
                ffi::enum_mysql_set_option::MYSQL_OPTION_MULTI_STATEMENTS_ON,
            );
        }
        self.did_an_error_occur()?;

        let result = f();

        unsafe {
            ffi::mysql_set_server_option(
                self.0.as_ptr(),
                ffi::enum_mysql_set_option::MYSQL_OPTION_MULTI_STATEMENTS_OFF,
            );
        }
        self.did_an_error_occur()?;

        result
    }

    pub(super) fn prepare<DB: MysqlLikeBackend>(
        &self,
        query: &str,
        _: PrepareForCache,
        _: &[MysqlType],
    ) -> QueryResult<Statement<DB>> {
        let stmt = unsafe { ffi::mysql_stmt_init(self.0.as_ptr()) };
        // It is documented that the only reason `mysql_stmt_init` will fail
        // is because of OOM.
        // https://dev.mysql.com/doc/refman/5.7/en/mysql-stmt-init.html
        let stmt = NonNull::new(stmt).expect("Out of memory creating prepared statement");
        let stmt = Statement::new(stmt);
        stmt.prepare(query)?;
        Ok(stmt)
    }

    fn did_an_error_occur(&self) -> QueryResult<()> {
        use crate::result::DatabaseErrorKind;
        use crate::result::Error::DatabaseError;

        let error_message = self.last_error_message();
        if error_message.is_empty() {
            Ok(())
        } else {
            let error_number = self.last_error_number();
            Err(DatabaseError(
                DatabaseErrorKind::Unknown,
                Box::new(MysqlLikeErrorInformation {
                    message: error_message,
                    sqlstate: self.last_error_sqlstate(),
                    native_code: i32::try_from(error_number).ok().filter(|&code| code != 0),
                }),
            ))
        }
    }

    fn last_error_number(&self) -> u32 {
        // SAFETY: `self.0` is the live handle owned by `self`.
        unsafe { ffi::mysql_errno(self.0.as_ptr()) }
    }

    fn flush_pending_results(&self) -> QueryResult<()> {
        // We may have a result to process before advancing
        self.consume_current_result()?;
        while self.more_results() {
            self.next_result()?;
            self.consume_current_result()?;
        }
        Ok(())
    }

    fn consume_current_result(&self) -> QueryResult<()> {
        unsafe {
            let res = ffi::mysql_store_result(self.0.as_ptr());
            if !res.is_null() {
                ffi::mysql_free_result(res);
            }
        }
        self.did_an_error_occur()
    }

    fn more_results(&self) -> bool {
        unsafe { ffi::mysql_more_results(self.0.as_ptr()) != ffi_false() }
    }

    fn next_result(&self) -> QueryResult<()> {
        unsafe { ffi::mysql_next_result(self.0.as_ptr()) };
        self.did_an_error_occur()
    }

    fn set_ssl_mode(&self, ssl_mode: mysqlclient_sys::mysql_ssl_mode) {
        cfg_if::cfg_if! {
            if #[cfg(mariadbbuild)] {
                use mysqlclient_sys::mysql_ssl_mode::{
                SSL_MODE_PREFERRED, SSL_MODE_REQUIRED, SSL_MODE_VERIFY_CA, SSL_MODE_VERIFY_IDENTITY,
                };
                 let falsev = mysqlclient_sys::FALSE;
                 let falsevptr: *const u32 = &(falsev as u32);
                 let falsevptractivated =
                     ptr::NonNull::new(falsevptr as *mut u32).expect("NonNull::new failed");
                let truev = mysqlclient_sys::TRUE;
                let truevptr: *const u32 = &(truev as u32);
                let truevptractivated =
                    ptr::NonNull::new(truevptr as *mut u32).expect("NonNull::new failed");
                match ssl_mode {
                    SSL_MODE_PREFERRED => unsafe {
                        mysqlclient_sys::mysql_optionsv(
                            self.0.as_ptr(),
                            mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_ENFORCE,
                            truevptractivated.as_ptr() as *const core::ffi::c_void,
                        );
                        mysqlclient_sys::mysql_optionsv(
                            self.0.as_ptr(),
                            mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_VERIFY_SERVER_CERT,
                            falsevptractivated.as_ptr() as *const core::ffi::c_void,
                        );
                    },
                    SSL_MODE_REQUIRED | SSL_MODE_VERIFY_CA | SSL_MODE_VERIFY_IDENTITY => {
                        unsafe {
                            mysqlclient_sys::mysql_optionsv(
                                self.0.as_ptr(),
                                mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_ENFORCE,
                                truevptractivated.as_ptr() as *const core::ffi::c_void,
                            );
                        }
                        unsafe {
                            mysqlclient_sys::mysql_optionsv(
                                self.0.as_ptr(),
                                mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_VERIFY_SERVER_CERT,
                                truevptractivated.as_ptr() as *const core::ffi::c_void,
                            );
                        }
                    }
                    _ => (),
                }
            } else {
                    let v = ssl_mode as u32;
                    let v_ptr: *const u32 = &v;
                    let n = ptr::NonNull::new(v_ptr as *mut u32).expect("NonNull::new failed");
                    unsafe {
                        mysqlclient_sys::mysql_options(
                            self.0.as_ptr(),
                            mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_MODE,
                            n.as_ptr() as *const core::ffi::c_void,
                        )
                    };
                }
        };
    }

    fn set_ssl_ca(&self, ssl_ca: &CStr) {
        unsafe {
            mysqlclient_sys::mysql_options(
                self.0.as_ptr(),
                mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_CA,
                ssl_ca.as_ptr() as *const core::ffi::c_void,
            )
        };
    }

    fn set_ssl_cert(&self, ssl_cert: &CStr) {
        unsafe {
            mysqlclient_sys::mysql_options(
                self.0.as_ptr(),
                mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_CERT,
                ssl_cert.as_ptr() as *const core::ffi::c_void,
            )
        };
    }

    fn set_ssl_key(&self, ssl_key: &CStr) {
        unsafe {
            mysqlclient_sys::mysql_options(
                self.0.as_ptr(),
                mysqlclient_sys::mysql_option::MYSQL_OPT_SSL_KEY,
                ssl_key.as_ptr() as *const core::ffi::c_void,
            )
        };
    }

    fn set_local_infile(&self, local_infile: bool) {
        let v = local_infile as u32;
        let v_ptr: *const u32 = &v;
        let n = ptr::NonNull::new(v_ptr as *mut u32).expect("NonNull::new failed");
        unsafe {
            mysqlclient_sys::mysql_options(
                self.0.as_ptr(),
                mysqlclient_sys::mysql_option::MYSQL_OPT_LOCAL_INFILE,
                n.as_ptr() as *const core::ffi::c_void,
            )
        };
    }
}

impl Drop for RawConnection {
    fn drop(&mut self) {
        unsafe {
            ffi::mysql_close(self.0.as_ptr());
        }
    }
}

/// > In a non-multi-threaded environment, `mysql_init()` invokes
/// > `mysql_library_init()` automatically as necessary. However,
/// > `mysql_library_init()` is not thread-safe in a multi-threaded environment,
/// > and thus neither is `mysql_init()`. Before calling `mysql_init()`, either
/// > call `mysql_library_init()` prior to spawning any threads, or use a mutex
/// > to protect the `mysql_library_init()` call. This should be done prior to
/// > any other client library call.
///
/// <https://dev.mysql.com/doc/c-api/8.4/en/mysql-init.html>
static MYSQL_THREAD_UNSAFE_INIT: Once = Once::new();

fn perform_thread_unsafe_library_initialization() {
    MYSQL_THREAD_UNSAFE_INIT.call_once(|| {
        // mysql_library_init is defined by `#define mysql_library_init mysql_server_init`
        // which isn't picked up by bindgen
        let error_code = unsafe { ffi::mysql_server_init(0, ptr::null_mut(), ptr::null_mut()) };
        if error_code != 0 {
            // FIXME: This is documented as Nonzero if an error occurred.
            // Presumably the value has some sort of meaning that we should
            // reflect in this message. We are going to panic instead of return
            // an error here, since the documentation does not indicate whether
            // it is safe to call this function twice if the first call failed,
            // so I will assume it is not.
            panic!("Unable to perform MySQL global initialization");
        }
    })
}
