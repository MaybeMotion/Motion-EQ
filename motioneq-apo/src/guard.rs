//! Panic firewalls for the COM boundary. A Rust panic must never unwind
//! into audiodg.exe: it would take all system audio down with it.

use std::panic::{catch_unwind, AssertUnwindSafe};
use windows::Win32::Foundation::E_UNEXPECTED;
use windows_core::{Result, HRESULT};

/// Runs `f`; a panic becomes `E_UNEXPECTED`.
pub fn result<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
}

/// Runs `f`; a panic becomes `E_UNEXPECTED`.
pub fn hresult(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_UNEXPECTED)
}

/// Runs `f`; a panic returns `fallback`.
pub fn value<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}
