//! The few per-user registry values EmailOps keeps: starting at sign-in and
//! registering as a mail app.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

use crate::models::error::{AppError, Result};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `HKCU\Software\…` without the hive: every key here belongs to the user.
fn subkey(key: &str) -> Vec<u16> {
    wide(key.strip_prefix(r"HKCU\").unwrap_or(key))
}

fn failed(action: &str, key: &str, code: u32) -> AppError {
    let reason = std::io::Error::from_raw_os_error(code as i32);
    AppError::IoError(format!("could not {action} {key}: {reason}"))
}

/// Write a string value, creating the key; `name: None` is the key's default value.
pub fn set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
    let subkey = subkey(key);
    let name = name.map(wide);
    let value = wide(value);
    // SAFETY: every pointer is to a NUL-terminated buffer that outlives the
    // call, and the size is that of `value` in bytes, its NUL included.
    let code = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
            REG_SZ,
            value.as_ptr().cast::<c_void>(),
            std::mem::size_of_val(value.as_slice()) as u32,
        )
    };
    match code {
        ERROR_SUCCESS => Ok(()),
        code => Err(failed("write", key, code)),
    }
}

/// `None` when the key or the value does not exist.
pub fn get(key: &str, name: &str) -> Result<Option<String>> {
    let subkey = subkey(key);
    let name = wide(name);
    // Longer than any path or command line stored here.
    let mut buffer = vec![0u16; 32 * 1024];
    let mut bytes = std::mem::size_of_val(buffer.as_slice()) as u32;
    // SAFETY: the names are NUL-terminated, and `bytes` is the size of `buffer`,
    // which the call never exceeds. It always writes a NUL-terminated string.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast::<c_void>(),
            &mut bytes,
        )
    };
    match code {
        ERROR_SUCCESS => {
            let text = buffer.split(|c| *c == 0).next().unwrap_or_default();
            Ok(Some(String::from_utf16_lossy(text)))
        }
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        code => Err(failed("read", key, code)),
    }
}

pub fn delete_value(key: &str, name: &str) -> Result<()> {
    let subkey = subkey(key);
    let wide_name = wide(name);
    // SAFETY: both pointers are to NUL-terminated buffers that outlive the call.
    let code = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, subkey.as_ptr(), wide_name.as_ptr()) };
    match code {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
        code => Err(failed(&format!("delete {name} from"), key, code)),
    }
}
