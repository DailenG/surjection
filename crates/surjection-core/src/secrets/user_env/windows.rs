//! The real [`UserEnvBackend`] on Windows: `HKCU\Environment` through the
//! registry API and the `WM_SETTINGCHANGE` broadcast (#58), plus reading
//! the system variables for [`UserEnvBackend::persistent`] (#57).
//!
//! The only module of the workspace allowed `unsafe` (four registry calls
//! and one `SendMessageTimeoutW`); `tests/unsafe_code.rs` keeps it that way.
//! Every wide string is built and owned here for the length of the call, no
//! raw pointer or handle leaves the module, and every return code is
//! checked. Values are written as `REG_SZ` only (never `REG_EXPAND_SZ`, so
//! a `%` in a token stays as typed), under `HKEY_CURRENT_USER` only (`HKLM`
//! is only read), and never through `setx` (which would put the value on a
//! command line).
#![allow(unsafe_code)]

use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ,
    REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};

use super::{BROADCAST_TIMEOUT_MS, ENVIRONMENT_KEY, UserEnvBackend};
use crate::error::{CoreError, ErrorCode};
use crate::secrets::SecretValue;

/// `HKCU\Environment` of the signed-in user.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsUserEnv;

/// `text` as a NUL-terminated UTF-16 string, allocated once at its exact
/// size, so no reallocation leaves a copy of a value behind.
fn wide(text: &str) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.encode_utf16().count() + 1);
    out.extend(text.encode_utf16());
    out.push(0);
    out
}

fn failed(what: &str, code: WIN32_ERROR) -> CoreError {
    CoreError::new(ErrorCode::IoError, format!("{what} (Windows error {code})"))
}

/// Where Windows keeps one kind of variable.
#[derive(Clone, Copy)]
struct Hive {
    root: HKEY,
    subkey: &'static str,
    /// How messages name it.
    label: &'static str,
}

/// User variables (the only ones Surjection writes).
const USER: Hive = Hive {
    root: HKEY_CURRENT_USER,
    subkey: ENVIRONMENT_KEY,
    label: "HKCU\\Environment",
};

/// System variables, read only.
const SYSTEM: Hive = Hive {
    root: HKEY_LOCAL_MACHINE,
    subkey: "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
    label: "the system environment",
};

/// An open registry key, closed on drop.
struct Key(HKEY);

impl Key {
    /// `hive` with `access`; `None` when the key does not exist.
    fn open(hive: Hive, access: u32) -> Result<Option<Self>, CoreError> {
        let subkey = wide(hive.subkey);
        let mut handle: HKEY = ptr::null_mut();
        // SAFETY: `subkey` is a NUL-terminated UTF-16 string that outlives
        // the call; `handle` is a valid out pointer to a local.
        let code = unsafe { RegOpenKeyExW(hive.root, subkey.as_ptr(), 0, access, &raw mut handle) };
        match code {
            ERROR_SUCCESS => Ok(Some(Self(handle))),
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => Err(failed(&format!("cannot open {}", hive.label), code)),
        }
    }

    /// `HKCU\Environment` with `access`.
    fn environment(access: u32) -> Result<Self, CoreError> {
        Self::open(USER, access)?
            .ok_or_else(|| failed(&format!("cannot open {}", USER.label), ERROR_FILE_NOT_FOUND))
    }

    /// The text value `name` and whether it is `REG_EXPAND_SZ`; `None`
    /// when it is not set.
    fn text(&self, hive: Hive, name: &str) -> Result<Option<(SecretValue, bool)>, CoreError> {
        let label = hive.label;
        let value_name = wide(name);
        let mut buffer: Vec<u16> = vec![0; 256];
        loop {
            let mut kind: u32 = 0;
            let mut bytes = u32::try_from(buffer.len() * 2).unwrap_or(u32::MAX);
            // SAFETY: `value_name` is NUL-terminated and outlives the call;
            // `buffer` has room for `bytes` bytes; `kind` and `bytes` are
            // valid out pointers to locals.
            let code = unsafe {
                RegQueryValueExW(
                    self.0,
                    value_name.as_ptr(),
                    ptr::null(),
                    &raw mut kind,
                    buffer.as_mut_ptr().cast::<u8>(),
                    &raw mut bytes,
                )
            };
            match code {
                ERROR_SUCCESS => {
                    if kind != REG_SZ && kind != REG_EXPAND_SZ {
                        wipe(&mut buffer);
                        return Err(CoreError::new(
                            ErrorCode::InvalidValue,
                            format!("{name} in {label} is not a text value"),
                        ));
                    }
                    let units = (bytes as usize / 2).min(buffer.len());
                    let text = &buffer[..units];
                    let end = text.iter().position(|unit| *unit == 0).unwrap_or(units);
                    let value = String::from_utf16(&text[..end]).map_err(|_| {
                        CoreError::new(
                            ErrorCode::InvalidValue,
                            format!("{name} in {label} is not valid UTF-16"),
                        )
                    });
                    wipe(&mut buffer);
                    return value
                        .map(|value| Some((SecretValue::new(value), kind == REG_EXPAND_SZ)));
                }
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => {
                    wipe(&mut buffer);
                    buffer = vec![0; (bytes as usize).div_ceil(2) + 1];
                }
                code => {
                    wipe(&mut buffer);
                    return Err(failed(&format!("cannot read {name} in {label}"), code));
                }
            }
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by `RegOpenKeyExW` and is closed once,
        // here. A failure to close leaves nothing to do.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Overwrites a buffer that held a value before it is freed, with volatile
/// writes the compiler cannot drop as dead stores.
fn wipe(buffer: &mut [u16]) {
    for unit in buffer.iter_mut() {
        // SAFETY: `unit` is a valid, aligned, exclusive reference into
        // `buffer`.
        unsafe { ptr::write_volatile(unit, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// `%NAME%` in a `REG_EXPAND_SZ` value replaced as Windows does when it
/// builds a new program's environment (`ExpandEnvironmentStrings`): by the
/// value `var` gives, else the whole `%NAME%` left as typed; a `%` with no
/// closing one stays too.
fn expand(text: &str, var: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match (!name.is_empty()).then(|| var(name)).flatten() {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + end + 2]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

impl UserEnvBackend for WindowsUserEnv {
    fn name(&self) -> &str {
        "HKCU\\Environment"
    }

    fn get(&self, name: &str) -> Result<Option<SecretValue>, CoreError> {
        let Some(key) = Key::open(USER, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        Ok(key.text(USER, name)?.map(|(value, _)| value))
    }

    fn persistent(&self, name: &str) -> Result<Option<SecretValue>, CoreError> {
        for hive in [USER, SYSTEM] {
            let Some(key) = Key::open(hive, KEY_QUERY_VALUE)? else {
                continue;
            };
            if let Some((value, expandable)) = key.text(hive, name)? {
                if !expandable {
                    return Ok(Some(value));
                }
                let expanded = expand(value.expose(), |var| std::env::var(var).ok());
                return Ok(Some(SecretValue::new(expanded)));
            }
        }
        Ok(None)
    }

    fn set(&self, name: &str, value: &SecretValue) -> Result<(), CoreError> {
        let key = Key::environment(KEY_SET_VALUE)?;
        let value_name = wide(name);
        let mut data = wide(value.expose());
        let bytes = u32::try_from(data.len() * 2).map_err(|_| {
            CoreError::new(
                ErrorCode::InvalidValue,
                format!("the value of {name} is too long"),
            )
        });
        let code = bytes.map(|bytes| {
            // SAFETY: `value_name` and `data` are NUL-terminated UTF-16
            // strings that outlive the call; `bytes` is the size of `data`
            // in bytes, terminator included, as REG_SZ requires.
            unsafe {
                RegSetValueExW(
                    key.0,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast::<u8>(),
                    bytes,
                )
            }
        });
        wipe(&mut data);
        match code? {
            ERROR_SUCCESS => Ok(()),
            code => Err(failed(
                &format!("cannot write {name} to HKCU\\Environment"),
                code,
            )),
        }
    }

    fn remove(&self, name: &str) -> Result<bool, CoreError> {
        let key = Key::environment(KEY_SET_VALUE)?;
        let value_name = wide(name);
        // SAFETY: `value_name` is NUL-terminated and outlives the call.
        let code = unsafe { RegDeleteValueW(key.0, value_name.as_ptr()) };
        match code {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            code => Err(failed(
                &format!("cannot delete {name} from HKCU\\Environment"),
                code,
            )),
        }
    }

    fn broadcast(&self) -> Result<(), CoreError> {
        let area = wide("Environment");
        let mut result: usize = 0;
        // SAFETY: `area` is a NUL-terminated UTF-16 string that outlives the
        // call (SMTO_ABORTIFHUNG with a timeout: the call returns); `result`
        // is a valid out pointer to a local.
        let sent = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                area.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                BROADCAST_TIMEOUT_MS,
                &raw mut result,
            )
        };
        if sent == 0 {
            return Err(CoreError::new(
                ErrorCode::IoError,
                "the WM_SETTINGCHANGE broadcast did not complete; programs started from Explorer \
                 may not see the change until you sign out and back in",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_are_nul_terminated_utf16() {
        assert_eq!(wide("A%b"), vec![0x41, 0x25, 0x62, 0]);
        assert_eq!(wide(""), vec![0]);
    }

    #[test]
    fn expandable_values_expand_known_variables_only() {
        let var = |name: &str| match name {
            "ROOT" => Some("C:\\fake".to_owned()),
            "PATH" => Some("P".to_owned()),
            _ => None,
        };
        assert_eq!(expand("%ROOT%\\bin", var), "C:\\fake\\bin");
        assert_eq!(expand("a%UNSET%b%ROOT%", var), "a%UNSET%bC:\\fake");
        // An unknown reference keeps its closing `%`; the scan goes on after it.
        assert_eq!(expand("%UNSET%PATH%ROOT%", var), "%UNSET%PATHC:\\fake");
        assert_eq!(expand("100%", var), "100%");
        assert_eq!(expand("50% of %ROOT", var), "50% of %ROOT");
        assert_eq!(expand("%%ROOT%", var), "%%ROOT%");
        assert_eq!(expand("plain", var), "plain");
    }

    /// Reads the real registry (never writes it): `ComSpec` is a system
    /// variable on every Windows machine, `REG_EXPAND_SZ`
    /// (`%SystemRoot%\system32\cmd.exe`), and no user variable.
    #[test]
    fn persistent_reads_an_expanded_system_variable() {
        let value = WindowsUserEnv.persistent("ComSpec").unwrap().unwrap();
        let value = value.expose();
        assert!(!value.contains('%'), "{value}");
        assert!(
            value.to_ascii_lowercase().ends_with("\\system32\\cmd.exe"),
            "{value}"
        );
        assert!(
            WindowsUserEnv
                .persistent("SURJECTION_FAKE_UNSET_0057")
                .unwrap()
                .is_none()
        );
    }
}
