//! Secret providers (SPEC 11.2, 11.11): the process environment, the OS
//! keyring and the 1Password CLI. A [`Resolver`] dispatches a reference to
//! its provider and records every value it hands out in the process's
//! [`SecretMemory`], so the leak scanner can refuse a commit that holds it.

pub mod env;
pub mod keyring;
pub mod onepassword;

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::env::Env;
use crate::error::ErrorCode;
use crate::secrets::SecretValue;
use crate::secrets::grammar::SecretRef;
use crate::secrets::providers::keyring::KeyringBackend;
use crate::secrets::providers::onepassword::{OpCli, OpFeature};
use crate::secrets::scanner::SecretMemory;
use crate::secrets::status::{Resolution, SecretStatus};
use crate::secrets::user_env::UserEnvBackend;

/// Which provider resolves a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    /// `env:NAME`
    Env,
    /// `keyring://service/account`
    Keyring,
    /// `op://...` and `op-env://...`
    OnePassword,
}

impl ProviderKind {
    /// Stable `snake_case` name.
    pub const fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Env => "env",
            ProviderKind::Keyring => "keyring",
            ProviderKind::OnePassword => "onepassword",
        }
    }
}

/// Whether a provider can be used on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderState {
    Available,
    /// Not installed or not running ("1Password CLI not found").
    Unavailable,
    /// Installed, but its version could not be read.
    Error,
}

impl ProviderState {
    pub const fn as_str(self) -> &'static str {
        match self {
            ProviderState::Available => "available",
            ProviderState::Unavailable => "unavailable",
            ProviderState::Error => "error",
        }
    }
}

/// One provider as `surject secrets providers` reports it. Detection only:
/// nothing here signs in or prompts (SPEC 11.11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInfo {
    pub kind: ProviderKind,
    pub state: ProviderState,
    /// English detail ("1Password CLI not found", "Windows Credential
    /// Manager", the `op` path).
    pub detail: String,
    pub version: Option<String>,
    /// Version-gated features and whether this machine has them.
    pub features: Vec<(OpFeature, bool)>,
}

/// The providers of this machine, by kind.
pub fn describe(keyring: &dyn KeyringBackend, op: &OpCli) -> Vec<ProviderInfo> {
    vec![
        ProviderInfo {
            kind: ProviderKind::Env,
            state: ProviderState::Available,
            detail: "process environment".to_owned(),
            version: None,
            features: Vec::new(),
        },
        ProviderInfo {
            kind: ProviderKind::Keyring,
            state: ProviderState::Available,
            detail: keyring.name().to_owned(),
            version: None,
            features: Vec::new(),
        },
        op.info(),
    ]
}

/// Resolves references with this machine's providers.
pub struct Resolver<'a> {
    env: &'a Env,
    keyring: &'a dyn KeyringBackend,
    op: &'a OpCli,
    memory: Arc<SecretMemory>,
    /// This machine's user environment: the variables Surjection set there
    /// are read there instead of in this process's environment (which
    /// predates them), and any other `env:` source this process lacks is
    /// read as a user or system variable (Windows), as `surject exec` does.
    user_env: Option<(&'a dyn UserEnvBackend, BTreeSet<String>)>,
}

impl Resolver<'_> {
    /// Who `op` signs in as for this resolver's calls.
    pub fn op_identity(&self) -> crate::secrets::delivery::OpIdentity {
        crate::secrets::delivery::OpIdentity::of(self.env)
    }
}

impl<'a> Resolver<'a> {
    /// `memory` is the process's [`SecretMemory`] (`Store::secret_memory`).
    pub fn new(
        env: &'a Env,
        keyring: &'a dyn KeyringBackend,
        op: &'a OpCli,
        memory: Arc<SecretMemory>,
    ) -> Self {
        Self {
            env,
            keyring,
            op,
            memory,
            user_env: None,
        }
    }

    /// Reads `env:NAME` for each of `names` (case-insensitive, as Windows
    /// compares them) from `backend` instead of the process environment:
    /// the variables `secrets user-env set` wrote ([`crate::secrets::user_env`]),
    /// so a check right after setting one sees it. Any other `env:NAME`
    /// this process lacks is read with [`UserEnvBackend::persistent`] (a
    /// user or system variable on Windows), the way `surject exec` reads it.
    pub fn with_user_env(
        mut self,
        backend: &'a dyn UserEnvBackend,
        names: BTreeSet<String>,
    ) -> Self {
        self.user_env = Some((backend, names));
        self
    }

    /// The user environment backend when `name` is one of its recorded
    /// variables.
    fn user_variable(&self, name: &str) -> Option<&'a dyn UserEnvBackend> {
        self.user_env.as_ref().and_then(|(backend, names)| {
            names
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
                .then_some(*backend)
        })
    }

    /// The value of `reference`. 1Password Environment variables have no
    /// value here: `op run --environment` hands them to the server process
    /// at start (SPEC 11.5); Surjection never calls `op environment read`.
    pub fn resolve(&self, reference: &SecretRef) -> Result<SecretValue, Resolution> {
        let value = match reference {
            SecretRef::Env { name } => match self.user_variable(name) {
                Some(backend) => match backend.get(name) {
                    Ok(Some(value)) => Ok(value),
                    Ok(None) => Err(Resolution::missing(format!(
                        "the user variable {name} Surjection set is no longer there"
                    ))),
                    Err(err) => Err(Resolution::error(err.message())),
                },
                None => match &self.user_env {
                    Some((backend, _)) => env::resolve_or_persistent(self.env, *backend, name),
                    None => env::resolve(self.env, name),
                },
            },
            SecretRef::Keyring { service, account } => {
                keyring::resolve(self.keyring, service, account)
            }
            SecretRef::OnePassword { .. } => self.op.read(self.env, &reference.to_string()),
            SecretRef::OnePasswordEnvironment { .. } => {
                self.op.require(OpFeature::Environments)?;
                Err(Resolution::new(
                    SecretStatus::Unverifiable,
                    "1Password Environment variables are read by `op run --environment` when a \
                     server starts, never by Surjection itself",
                ))
            }
        }?;
        self.memory.record(value.expose());
        Ok(value)
    }

    /// The status of `reference`; the value, if fetched, is dropped. May
    /// prompt (1Password approval), so only on an explicit check.
    pub fn check(&self, reference: &SecretRef) -> Resolution {
        match reference {
            SecretRef::OnePasswordEnvironment { environment, name } => self
                .op
                .check_environment_variable(self.env, environment, name),
            SecretRef::Env { name } if self.user_variable(name).is_some() => {
                match self.resolve(reference) {
                    Ok(_) => Resolution::new(
                        SecretStatus::Resolved,
                        format!("user variable {name}: {}", crate::secrets::user_env::LIMITS),
                    ),
                    Err(resolution) => resolution,
                }
            }
            SecretRef::Env { name } => match self.resolve(reference) {
                Ok(_) => match self.session_note(name) {
                    Some(note) => Resolution::new(SecretStatus::Resolved, note),
                    None => Resolution::resolved(),
                },
                Err(resolution) => resolution,
            },
            _ => match self.resolve(reference) {
                Ok(_) => Resolution::resolved(),
                Err(resolution) => resolution,
            },
        }
    }

    /// A note when `name` is in this process's environment but neither a
    /// user nor a system variable, on a machine that has those (Windows):
    /// Claude Desktop passes its servers only a fixed set of system
    /// variables (V2 CD-8), so they may not get it. Also when that could
    /// not be checked.
    fn session_note(&self, name: &str) -> Option<String> {
        self.env.var(name)?;
        let (backend, _) = self.user_env.as_ref()?;
        match backend.persistent(name) {
            Ok(Some(_)) => None,
            Ok(None) => Some(format!(
                "{name} is set in this session only, not as a user or system variable; Claude \
                 Desktop passes its servers only a fixed set of system variables, so they may \
                 not get it"
            )),
            Err(err) if err.code() == ErrorCode::NotSupportedOnOs => None,
            Err(err) => Some(format!(
                "{name} is set in this session; whether it is also a user or system variable, \
                 which Claude Desktop's servers need, could not be checked: {}",
                err.message()
            )),
        }
    }

    /// Stores `value` in the OS keyring and remembers it for the scanner.
    pub fn set_keyring(
        &self,
        service: &str,
        account: &str,
        value: &SecretValue,
    ) -> Result<(), Resolution> {
        self.memory.record(value.expose());
        self.keyring.set(service, account, value)
    }

    /// Deletes a keyring entry; `false` when there was none.
    pub fn delete_keyring(&self, service: &str, account: &str) -> Result<bool, Resolution> {
        self.keyring.delete(service, account)
    }
}
