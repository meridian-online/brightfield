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
//! store's kind, limits itself to no address, sets nothing of its own such as an
//! endpoint or a region, names a variable for exactly the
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

/// The banner that says the step `step` was saved without its credentials. Each
/// step has its own, so one step's credentials being declared takes down no
/// other step's warning.
#[must_use]
pub fn not_declared_banner(step: &str) -> String {
    format!("sink-credentials:{step}")
}

/// The banner that says an entry's variables could not be bound on this computer.
pub const NOT_BOUND_BANNER: &str = "sink-credentials-unbound";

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
    /// What this call added, when it wrote a new entry and did not find one:
    /// what [`withdraw`] takes back.
    pub added: Option<Added>,
}

/// What writing a new entry changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    /// The Protocol file's text before the entry was written.
    manifest_before: String,
    /// The variables bound for the entry.
    variables: Vec<String>,
}

/// **Take back an entry [`ensure_remote_sink_secret_binding`] wrote**, for a
/// step that was then not saved with it: the Protocol file is put back as it
/// was and the entry's variables are unbound. An entry that was found, and not
/// written, is left alone, since another step reads it.
pub fn withdraw(dir: &Path, vault: &mut CredentialsVault, declared: &SinkSecret) {
    let Some(added) = &declared.added else {
        return;
    };
    // Best effort: an entry left behind names variables and no value, and the
    // next save of a step with the same set uses it.
    let _ = std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        &added.manifest_before,
    );
    for variable in &added.variables {
        let _ = vault.unbind_protocol_var(dir, variable);
    }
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
    /// holds a connection string is declared by it alone: not by its key, and
    /// not with an endpoint, which the string carries and arc takes only
    /// beside a key.
    fn declared_slots(self, has: impl Fn(&str) -> bool) -> Vec<&'static str> {
        let by_connection = self == Self::Azure && has("connection_string");
        self.slots()
            .iter()
            .copied()
            .filter(|slot| has(slot))
            .filter(|slot| match (self, *slot) {
                (Self::Azure, "account_name" | "account_key" | "endpoint") => !by_connection,
                _ => true,
            })
            .collect()
    }
}

/// `label` as the name of an entry under `secrets:`, which arc holds to
/// `[a-z][a-z0-9_]*`: its letters and digits in lower case with `_` between
/// the runs of them, behind `kind` when that leaves it empty or opening on a
/// digit (`a_label_becomes_a_name_arc_takes`).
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
        // A setting written into the entry, such as another endpoint, is one the
        // set was not saved with.
        && decl.provider.is_none()
        && decl.region.is_none()
        && decl.endpoint.is_none()
        && decl.account_id.is_none()
        && decl.options.is_empty()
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
            added: None,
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
    let manifest_before = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
        .map_err(|why| format!("Could not read the Protocol file: {why}"))?;
    arc::spec::ensure_manifest_secret(dir, &name, &decl).map_err(|e| e.to_string())?;
    let mut unbound = Vec::new();
    let mut variables = Vec::new();
    for slot in &slots {
        let variable = variable(&name, slot);
        match vault.bind_protocol_var(dir, &variable, entry_id, Some((*slot).to_string())) {
            Ok(()) => variables.push(variable),
            Err(why) => unbound.push(format!("{variable}: {why}")),
        }
    }
    Ok(SinkSecret {
        name,
        unbound,
        added: Some(Added {
            manifest_before,
            variables,
        }),
    })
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

    /// Each shape an entry is declared in is one arc takes: arc's own check
    /// reads it, on a Protocol file in a temporary folder.
    #[test]
    fn arc_takes_each_declared_shape() {
        use crate::secrets::{GroupTemplate, MemorySecretStore};
        let sets: [(RemoteService, GroupTemplate, &[&str]); 6] = [
            (
                RemoteService::S3,
                GroupTemplate::S3R2,
                &["key_id", "secret"],
            ),
            (
                RemoteService::S3,
                GroupTemplate::S3R2,
                &["key_id", "secret", "session_token", "region", "endpoint"],
            ),
            (
                RemoteService::R2,
                GroupTemplate::S3R2,
                &["key_id", "secret", "account_id"],
            ),
            (
                RemoteService::Gcs,
                GroupTemplate::Custom,
                &["key_id", "secret"],
            ),
            (
                RemoteService::Azure,
                GroupTemplate::AzureBlob,
                &["connection_string", "endpoint"],
            ),
            (
                RemoteService::Azure,
                GroupTemplate::AzureBlob,
                &["account_name", "account_key", "endpoint"],
            ),
        ];
        for (service, template, held) in sets {
            let dir = tempfile::tempdir().expect("a temp folder");
            std::fs::write(
                dir.path().join(arc::spec::MANIFEST_FILENAME),
                "name: t\nsteps:\n  - name: a\n    sql: models/a.sql\n",
            )
            .expect("the Protocol file writes");
            let mut vault =
                CredentialsVault::in_memory(std::sync::Arc::new(MemorySecretStore::new()));
            let slots = held
                .iter()
                .map(|slot| ((*slot).to_string(), "v".to_string()))
                .collect();
            let entry = vault.add_group("Team", template, &slots).expect("a set");
            let id = entry.id;
            let declared = ensure_remote_sink_secret_binding(dir.path(), &mut vault, &id, service)
                .unwrap_or_else(|why| panic!("{service:?} {held:?}: {why}"));
            assert!(declared.unbound.is_empty(), "{:?}", declared.unbound);
            let manifest = Manifest::load(dir.path()).expect("the file still reads");
            assert!(manifest.secrets.contains_key(&declared.name));

            // Asked again, the entry is found and nothing is added.
            let again = ensure_remote_sink_secret_binding(dir.path(), &mut vault, &id, service)
                .expect("found again");
            assert_eq!(again.name, declared.name);
            assert!(again.added.is_none());

            // Taken back, the file and the bindings are as they were.
            withdraw(dir.path(), &mut vault, &declared);
            let manifest = Manifest::load(dir.path()).expect("the file reads");
            assert!(manifest.secrets.is_empty());
            assert!(vault
                .bindings_for_protocol(dir.path())
                .is_none_or(BTreeMap::is_empty));
        }
    }

    /// An entry that sets an endpoint of its own is not the set's, though its
    /// variables are bound to the set: a step saved with the set gets an entry
    /// of its own.
    #[test]
    fn an_entry_with_a_setting_of_its_own_is_not_used_again() {
        use crate::secrets::{GroupTemplate, MemorySecretStore};
        let dir = tempfile::tempdir().expect("a temp folder");
        std::fs::write(
            dir.path().join(arc::spec::MANIFEST_FILENAME),
            "name: t\nsecrets:\n  staging:\n    type: s3\n    endpoint: staging.example\n    \
             env:\n      key_id: STAGING_KEY_ID\n      secret: STAGING_SECRET\nsteps:\n  - name: \
             a\n    sql: models/a.sql\n",
        )
        .expect("the Protocol file writes");
        let mut vault = CredentialsVault::in_memory(std::sync::Arc::new(MemorySecretStore::new()));
        let slots = [("key_id", "k"), ("secret", "s")]
            .into_iter()
            .map(|(slot, value)| (slot.to_string(), value.to_string()))
            .collect();
        let id = vault
            .add_group("Team", GroupTemplate::S3R2, &slots)
            .expect("a set")
            .id;
        for (variable, slot) in [("STAGING_KEY_ID", "key_id"), ("STAGING_SECRET", "secret")] {
            vault
                .bind_protocol_var(dir.path(), variable, id.as_str(), Some(slot.to_string()))
                .expect("bound");
        }
        let declared =
            ensure_remote_sink_secret_binding(dir.path(), &mut vault, &id, RemoteService::S3)
                .expect("declared");
        assert_ne!(declared.name, "staging");
        assert!(declared.added.is_some());
        let manifest = Manifest::load(dir.path()).expect("the file reads");
        assert_eq!(manifest.secrets.len(), 2);
        assert!(manifest.secrets[&declared.name].endpoint.is_none());
    }

    #[test]
    fn azure_is_declared_one_way() {
        let service = RemoteService::Azure;
        let all = |_: &str| true;
        assert_eq!(service.declared_slots(all), ["connection_string"]);
        let by_key = |slot: &str| slot != "connection_string";
        assert_eq!(
            service.declared_slots(by_key),
            ["account_name", "account_key", "endpoint"]
        );
    }
}
