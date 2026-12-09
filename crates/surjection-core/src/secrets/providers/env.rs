//! `env:NAME`: a variable of Surjection's own environment (the injected
//! [`Env`]). Unset is `missing`, even when a client's environment has the
//! variable: Surjection cannot see a client's environment (SPEC 11.3). On
//! Windows, [`resolve_or_persistent`] also reads the user or system
//! variable, for a process started without it (#57).

use crate::env::Env;
use crate::error::ErrorCode;
use crate::secrets::SecretValue;
use crate::secrets::status::Resolution;
use crate::secrets::user_env::UserEnvBackend;

pub fn resolve(env: &Env, name: &str) -> Result<SecretValue, Resolution> {
    let Some(value) = env.var(name) else {
        return Err(Resolution::missing(format!(
            "environment variable {name} is not set"
        )));
    };
    value
        .to_str()
        .map(SecretValue::new)
        .ok_or_else(|| Resolution::error(format!("environment variable {name} is not UTF-8")))
}

/// [`resolve`], or, when `name` is not in `env`, the variable as Windows
/// gives it to programs started from now on ([`UserEnvBackend::persistent`]:
/// the user variable, else the system variable). Clients that start
/// servers with a fixed environment (Claude Desktop) pass neither to
/// `surject exec`, so exec reads it there. Where `backend` is unsupported
/// (macOS, Linux) the result is [`resolve`]'s; a variable in neither place
/// keeps its message.
pub fn resolve_or_persistent(
    env: &Env,
    backend: &dyn UserEnvBackend,
    name: &str,
) -> Result<SecretValue, Resolution> {
    let missing = match resolve(env, name) {
        Err(resolution) if env.var(name).is_none() => resolution,
        other => return other,
    };
    match backend.persistent(name) {
        Ok(Some(value)) => Ok(value),
        Ok(None) => Err(missing),
        Err(err) if err.code() == ErrorCode::NotSupportedOnOs => Err(missing),
        Err(err) => Err(Resolution::error(err.message())),
    }
}
