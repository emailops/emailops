//! The few per-user registry writes EmailOps makes, through Windows' own
//! `reg.exe`: starting at sign-in and registering as a mail app.

use std::os::windows::process::CommandExt;
use std::process::{Command, Output};

use crate::models::error::{AppError, Result};

/// Do not flash a console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn reg(args: &[&str]) -> Result<Output> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Command::new(format!(r"{root}\System32\reg.exe"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| AppError::IoError(format!("reg.exe: {e}")))
}

/// Write a string value; `name: None` is the key's default value.
pub fn set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
    let mut args = vec!["add", key];
    match name {
        Some(name) => args.extend(["/v", name]),
        None => args.push("/ve"),
    }
    args.extend(["/t", "REG_SZ", "/d", value, "/f"]);
    let out = reg(&args)?;
    if out.status.success() {
        return Ok(());
    }
    Err(AppError::IoError(format!(
        "could not write {key}: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    )))
}

/// `None` when the key or the value does not exist.
pub fn get(key: &str, name: &str) -> Result<Option<String>> {
    let out = reg(&["query", key, "/v", name])?;
    // `    name    REG_SZ    value`
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| line.split_once("REG_SZ"))
        .map(|(_, value)| value.trim().to_string()))
}

pub fn delete_value(key: &str, name: &str) -> Result<()> {
    if get(key, name)?.is_none() {
        return Ok(());
    }
    let out = reg(&["delete", key, "/v", name, "/f"])?;
    if out.status.success() {
        return Ok(());
    }
    Err(AppError::IoError(format!(
        "could not delete {name} from {key}: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    )))
}
