//! Read the scheduler's queue attributes without merging DNS-SD or user defaults.
#![allow(
    unsafe_code,
    reason = "The optional CUPS 2 client is loaded at runtime."
)]

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::OnceLock;

type Handle = *mut c_void;
const GET_PRINTER_ATTRIBUTES: c_int = 0x000b;
const OPERATION: c_int = 0x01;
const BOOLEAN: c_int = 0x22;
const KEYWORD: c_int = 0x44;
const URI: c_int = 0x45;

// The name is sanitized by Settings before it can reach this request.
pub(super) fn is_temporary(queue: &str) -> Option<bool> {
    let resource = CString::new(format!("/printers/{queue}")).ok()?;
    let uri = CString::new(format!("ipp://localhost/printers/{queue}")).ok()?;
    let server = CString::new(super::LOCAL_SERVER).ok()?;
    static LIBRARY: OnceLock<Option<libloading::Library>> = OnceLock::new();
    // SAFETY: Use the libcups.so.2 ABI while the library is loaded. The
    // request transfers ownership to cupsDoRequest. We own the response and
    // connection and release them before returning.
    unsafe {
        let cups = LIBRARY
            .get_or_init(|| libloading::Library::new("libcups.so.2").ok())
            .as_ref()?;
        let connect = cups
            .get::<unsafe extern "C" fn(
                *const c_char,
                c_int,
                Handle,
                c_int,
                c_int,
                c_int,
                c_int,
                *mut c_int,
            ) -> Handle>(b"httpConnect2\0")
            .ok()?;
        let close = cups
            .get::<unsafe extern "C" fn(Handle)>(b"httpClose\0")
            .ok()?;
        let timeout = cups
            .get::<unsafe extern "C" fn(
                Handle,
                f64,
                Option<unsafe extern "C" fn(Handle, Handle) -> c_int>,
                Handle,
            )>(b"httpSetTimeout\0")
            .ok()?;
        let new = cups
            .get::<unsafe extern "C" fn(c_int) -> Handle>(b"ippNewRequest\0")
            .ok()?;
        let add = cups
            .get::<unsafe extern "C" fn(
                Handle,
                c_int,
                c_int,
                *const c_char,
                *const c_char,
                *const c_char,
            ) -> Handle>(b"ippAddString\0")
            .ok()?;
        let request = cups
            .get::<unsafe extern "C" fn(Handle, Handle, *const c_char) -> Handle>(
                b"cupsDoRequest\0",
            )
            .ok()?;
        let find = cups
            .get::<unsafe extern "C" fn(Handle, *const c_char, c_int) -> Handle>(
                b"ippFindAttribute\0",
            )
            .ok()?;
        let boolean = cups
            .get::<unsafe extern "C" fn(Handle, c_int) -> c_int>(b"ippGetBoolean\0")
            .ok()?;
        let delete = cups
            .get::<unsafe extern "C" fn(Handle)>(b"ippDelete\0")
            .ok()?;

        let http = connect(
            server.as_ptr(),
            631,
            null_mut(),
            libc::AF_UNIX,
            0,
            1,
            3000,
            null_mut(),
        );
        if http.is_null() {
            return None;
        }
        timeout(http, 3.0, None, null_mut());
        let query = new(GET_PRINTER_ATTRIBUTES);
        let result = if query.is_null() {
            None
        } else {
            add(
                query,
                OPERATION,
                URI,
                c"printer-uri".as_ptr(),
                null_mut(),
                uri.as_ptr(),
            );
            add(
                query,
                OPERATION,
                KEYWORD,
                c"requested-attributes".as_ptr(),
                null_mut(),
                c"printer-is-temporary".as_ptr(),
            );
            let response = request(http, query, resource.as_ptr());
            if response.is_null() {
                None
            } else {
                let attribute = find(response, c"printer-is-temporary".as_ptr(), BOOLEAN);
                let temporary = (!attribute.is_null()).then(|| boolean(attribute, 0) != 0);
                delete(response);
                temporary
            }
        };
        close(http);
        result
    }
}
