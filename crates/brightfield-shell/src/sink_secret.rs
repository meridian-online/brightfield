//! **The credentials of a step that writes to an object store**, as the
//! Protocol's file names them.
//!
//! A destination picked in the Destination modal with a saved credential set
//! holds that set's id and nothing else. arc signs a run's writes from a
//! `secrets.<name>:` entry at the top of `arcform.yaml`, which names an
//! environment variable for each value, and from the step naming that entry
//! under its own `secrets:`. So a Save does three things for such a step: it
//! finds or writes the entry ([`ensure_remote_sink_secret_binding`]), binds
//! each variable to the set's value for this Protocol on this computer, and
//! gives arc the entry's name to write on the step. No value is read from
//! Keychain here, and none reaches the file: the file holds variable names.
//!
//! **An entry is used again when it already stands for the set**: it is of the
//! store's kind, limits itself to no address, names a variable for exactly the
//! values the set would be declared with, and each is bound to that value of
//! that set for this Protocol. A second step saved with the same set therefore
//! adds nothing to the file. Otherwise a new entry is written, named from the
//! set's label (`Prod S3` gives `prod_s3`, with `PROD_S3_KEY_ID` and so on),
//! or with `_2`, `_3` after it when the name or one of its variables is taken.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use arc::spec::{Manifest, ServiceSecret, ServiceSecretType};

use crate::destination_picker::RemoteService;
use crate::secrets::{CredentialKind, CredentialsVault, SecretBinding};

/// The banner that says a step's credentials were not declared, or not bound.
pub const NOT_DECLARED_BANNER: &str = "sink-credentials";

/// The headline when a step was saved without its credentials.
pub const NOT_DECLARED_TITLE: &str = "Saved the step without its credentials";

/// The headline when the credentials are named in the file and not bound here.
pub const NOT_BOUND_TITLE: &str = "Saved the step, but not its credentials";

/// The entry a step's credentials are declared under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinkSecret {
    /// The entry's name under the Protocol file's `secrets:`, which the step
    /// names under its own.
    pub name: String,
    /// Why a variable could not be bound to its value on this computer, one
    /// sentence for each that could not. The entry is in the file all the
    /// same, and a run asks for what is not bound.
    pub unbound: Vec<String>,
}

impl RemoteService {
    /// The kind of secret arc declares for this store.
    const fn secret_type(self) -> ServiceSecretType {
        match self {
            Self::S3 => ServiceSecretType::S3,
            Self::R2 => ServiceSecretType::R2,
            Self::Gcs => ServiceSecretType::Gcs,
            Self::Azure => ServiceSecretType::Azure,
        }
    }

    /// The values of a set holding `has` that an entry for this store names,
    /// in the store's order. Azure signs in one way at a time, so a set that
    /// holds a connection string is declared by it and not by its key.
    fn declared_slots(self, has: impl Fn(&str) -> bool) -> Vec<&'static str> {
        let by_connection = self == Self::Azure && has("connection_string");
        self.slots()
            .iter()
            .copied()
            .filter(|slot| has(slot))
            .filter(|slot| match (self, *slot) {
                (Self::Azure, "account_name" | "account_key") => !by_connection,
                _ => true,
            })
            .collect()
    }
}

/// `label` as the name of an entry under `secrets:`, which arc holds to
/// `[a-z][a-z0-9_]*`: its letters and digits in lower case with `_` between
/// the runs of them, behind `kind` when that leaves nothing or opens on a
/// digit.
fn slug(label: &str, kind: &str) -> String {
    let mut out = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_');
    if out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.to_string()
    } else if out.is_empty() {
        kind.to_string()
    } else {
        format!("{kind}_{out}")
    }
}

/// The variable an entry named `name` reads its value `slot` from.
fn variable(name: &str, slot: &str) -> String {
    format!("{name}_{slot}").to_ascii_uppercase()
}

/// Whether `decl` already stands for the set `entry_id` declared by `slots`.
fn stands_for(
    decl: &ServiceSecret,
    kind: ServiceSecretType,
    slots: &[&'static str],
    entry_id: &str,
    bindings: &BTreeMap<String, SecretBinding>,
) -> bool {
    decl.r#type == kind
        && decl.scope.is_none()
        && decl.env.len() == slots.len()
        && slots.iter().all(|slot| {
            decl.env
                .get(*slot)
                .and_then(|variable| bindings.get(variable))
                .is_some_and(|bound| {
                    bound.entry_id == entry_id && bound.slot.as_deref() == Some(*slot)
                })
        })
}

/// **Find or write the entry the saved set `entry_id` is declared under** in
/// the Protocol in `dir`, for a step that writes to `service`, and bind its
/// variables to the set for this Protocol. The module's own words say when an
/// entry is used again and how a new one is named.
///
/// # Errors
///
/// A sentence for the reader, with the file and the bindings as they were:
/// the set is no longer saved, or holds too little to sign in to `service`;
/// the Protocol's file does not read; or arc refuses the entry.
pub fn ensure_remote_sink_secret_binding(
    dir: &Path,
    vault: &mut CredentialsVault,
    entry_id: &str,
    service: RemoteService,
) -> Result<SinkSecret, String> {
    let entry = vault
        .entry(entry_id)
        .ok_or("The credentials picked for this step are no longer saved on this computer.")?;
    let label = entry.label.clone();
    let CredentialKind::Group { slots: held, .. } = &entry.kind else {
        return Err(format!("{label} is one secret, not a set of credentials."));
    };
    let has = |slot: &str| held.contains_key(slot);
    if !service.enough(has) {
        return Err(format!(
            "{label} does not hold enough to sign in to {}.",
            service.label()
        ));
    }
    // arc signs R2 by its account, where a listing can go by an endpoint alone.
    if service == RemoteService::R2 && !has("account_id") {
        return Err(format!(
            "{label} holds no account ID, which a run needs to write to {}. Add one in Manage \
             credentials.",
            service.label()
        ));
    }
    let slots = service.declared_slots(has);
    let kind = service.secret_type();
    let manifest = Manifest::load(dir).map_err(|e| e.to_string())?;
    let bindings = vault
        .bindings_for_protocol(dir)
        .cloned()
        .unwrap_or_default();
    if let Some((name, _)) = manifest
        .secrets
        .iter()
        .find(|(_, decl)| stands_for(decl, kind, &slots, entry_id, &bindings))
    {
        return Ok(SinkSecret {
            name: name.clone(),
            unbound: Vec::new(),
        });
    }

    // A variable any part of the file reads, or that is bound for this
    // Protocol, is another's.
    let mut taken: BTreeSet<String> = bindings.keys().cloned().collect();
    taken.extend(
        arc::spec::required_secrets(&manifest)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|declared| declared.env_var),
    );
    taken.extend(
        manifest
            .secrets
            .values()
            .flat_map(|decl| decl.env.values().cloned()),
    );
    let base = slug(&label, service.credential_kind());
    let name = (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base}_{n}"),
        })
        .find(|name| {
            !manifest.secrets.contains_key(name)
                && !manifest.connections.contains_key(name)
                && slots
                    .iter()
                    .all(|slot| !taken.contains(&variable(name, slot)))
        })
        .expect("a number not yet used");
    let decl = ServiceSecret {
        r#type: kind,
        scope: None,
        provider: None,
        region: None,
        endpoint: None,
        account_id: None,
        options: BTreeMap::new(),
        env: slots
            .iter()
            .map(|slot| ((*slot).to_string(), variable(&name, slot)))
            .collect(),
    };
    arc::spec::ensure_manifest_secret(dir, &name, &decl).map_err(|e| e.to_string())?;
    let mut unbound = Vec::new();
    for slot in &slots {
        let variable = variable(&name, slot);
        if let Err(why) =
            vault.bind_protocol_var(dir, &variable, entry_id, Some((*slot).to_string()))
        {
            unbound.push(format!("{variable}: {why}"));
        }
    }
    Ok(SinkSecret { name, unbound })
}

/// **The saved set a step's `secrets` stand for** on this computer: the one
/// every variable of the first entry among them is bound to, for the Protocol
/// in `dir`. `None` when the step names no entry, or its entry is bound to no
/// one set here, as on a computer the Protocol was shared to.
#[must_use]
pub fn bound_credential(
    dir: &Path,
    vault: &CredentialsVault,
    secrets: &[String],
) -> Option<String> {
    let manifest = Manifest::load(dir).ok()?;
    let bindings = vault.bindings_for_protocol(dir)?;
    secrets.iter().find_map(|name| {
        let decl = manifest.secrets.get(name)?;
        let mut bound = decl.env.values().map(|variable| bindings.get(variable));
        let first = bound.next()??;
        bound
            .all(|other| other.is_some_and(|other| other.entry_id == first.entry_id))
            .then(|| first.entry_id.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_becomes_a_name_arc_takes() {
        for (label, name) in [
            ("Prod S3", "prod_s3"),
            ("  Team: R2 (EU)  ", "team_r2_eu"),
            ("2024 archive", "s3_2024_archive"),
            ("\u{e9}t\u{e9}", "t"),
            ("!!", "s3"),
        ] {
            assert_eq!(slug(label, "s3"), name, "{label:?}");
        }
        assert_eq!(variable("prod_s3", "key_id"), "PROD_S3_KEY_ID");
    }

    #[test]
    fn azure_is_declared_one_way() {
        let service = RemoteService::Azure;
        let all = |_: &str| true;
        assert_eq!(
            service.declared_slots(all),
            ["connection_string", "endpoint"]
        );
        let by_key = |slot: &str| slot != "connection_string";
        assert_eq!(
            service.declared_slots(by_key),
            ["account_name", "account_key", "endpoint"]
        );
    }
}
