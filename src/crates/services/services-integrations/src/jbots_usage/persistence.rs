use super::{Config, Source};
use openbitfun_services_core::credential_vault::CredentialVault;
use serde::{Deserialize, Serialize};
use std::path::Path;

const ENTRY: &str = "usage-settings-v1";
const MAX_STORE_BYTES: usize = 4 * 1024 * 1024;
const STORE_ERROR: &str = "Usage settings could not be opened or committed";

pub(super) fn vault(root: &Path) -> CredentialVault {
    CredentialVault::new(root.join("usage.key"), root.join("usage.vault"))
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Store {
    serial: u64,
    pub records: Vec<Record>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Record {
    pub id: u64,
    pub revision: u64,
    instance: Option<String>,
    model_ids: Vec<String>,
    connection: String,
    #[serde(default)]
    pub revoked: bool,
    pub config: Config,
}

impl Store {
    pub(super) async fn load(vault: &CredentialVault) -> Result<Self, String> {
        match vault.get(ENTRY).await.map_err(|_| STORE_ERROR)? {
            None => Ok(Self::default()),
            Some(bytes) if bytes.len() <= MAX_STORE_BYTES => {
                serde_json::from_slice(&bytes).map_err(|_| STORE_ERROR.into())
            }
            Some(_) => Err(STORE_ERROR.into()),
        }
    }

    pub(super) async fn load_reconciled(
        vault: &CredentialVault,
        sources: &[Source<'_>],
    ) -> Result<(Self, Vec<Option<usize>>), String> {
        let mut store = Self::load(vault).await?;
        let (assigned, dirty) = store.reconcile(sources)?;
        if dirty {
            store.commit(vault).await?;
        }
        Ok((store, assigned))
    }

    pub(super) async fn commit(&self, vault: &CredentialVault) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| STORE_ERROR)?;
        if bytes.len() > MAX_STORE_BYTES {
            return Err("Usage settings storage limit reached".into());
        }
        vault
            .set(ENTRY, &bytes)
            .await
            .map_err(|_| STORE_ERROR.into())
    }

    fn next_revision(&mut self) -> Result<u64, String> {
        self.serial = self.serial.checked_add(1).ok_or(STORE_ERROR)?;
        Ok(self.serial)
    }

    pub(super) fn save(
        &mut self,
        source: &Source<'_>,
        index: Option<usize>,
        mut config: Config,
    ) -> Result<usize, String> {
        let revision = self.next_revision()?;
        let id = index.map_or(revision, |i| self.records[i].id);
        config.legacy_allow_remote = index
            .map(|i| &self.records[i])
            .filter(|record| {
                !record.revoked
                    && record.instance == source.instance
                    && record.connection == source.connection
            })
            .and_then(|record| record.config.legacy_allow_remote);
        let record = Record {
            id,
            revision,
            instance: source.instance.clone(),
            model_ids: source.model_ids.clone(),
            connection: source.connection.clone(),
            revoked: false,
            config,
        };
        if let Some(i) = index {
            self.records[i] = record;
            Ok(i)
        } else {
            self.records.push(record);
            Ok(self.records.len() - 1)
        }
    }

    /// Follow surviving members of legacy groups. A split instance may keep its
    /// original connection, but a different connection never inherits its grant.
    pub(super) fn reconcile(
        &mut self,
        sources: &[Source<'_>],
    ) -> Result<(Vec<Option<usize>>, bool), String> {
        let mut claims = vec![Vec::new(); sources.len()];
        for (index, record) in self.records.iter().enumerate() {
            let mut matching = Vec::new();
            let mut changed = Vec::new();
            for (i, source) in sources.iter().enumerate() {
                let overlap = source
                    .model_ids
                    .iter()
                    .any(|id| record.model_ids.contains(id));
                let same_instance = record.instance.is_some() && record.instance == source.instance;
                if record.instance.is_some() && !same_instance || !same_instance && !overlap {
                    continue;
                }
                if record.connection == source.connection {
                    matching.push(i);
                } else if overlap {
                    changed.push(i);
                }
            }
            match (&matching[..], &changed[..]) {
                ([i], _) | ([], [i]) => claims[*i].push(index),
                _ => {}
            }
        }
        let mut assignments = vec![None; sources.len()];
        let mut seen = vec![false; self.records.len()];
        let mut dirty = false;
        for (i, (source, candidates)) in sources.iter().zip(claims).enumerate() {
            let mut active = candidates
                .iter()
                .copied()
                .filter(|&index| !self.records[index].revoked);
            let index = match (active.next(), active.next()) {
                (Some(index), None) => index,
                (None, None) => {
                    // Revoked records can recover a draft, never an authorization.
                    let Some(index) = candidates
                        .into_iter()
                        .max_by_key(|&index| self.records[index].revision)
                    else {
                        continue;
                    };
                    index
                }
                _ => continue,
            };
            assignments[i] = Some(index);
            seen[index] = true;
            let record = &self.records[index];
            if (!source.supported || record.connection != source.connection) && !record.revoked {
                self.revoke(index)?;
                dirty = true;
            }
            let record = &mut self.records[index];
            if record.instance != source.instance
                || record.model_ids != source.model_ids
                || record.connection != source.connection
            {
                // A different identity is not the same legacy sharing binding.
                // Changes to members alone can still follow the same connection.
                if record.instance != source.instance || record.connection != source.connection {
                    record.config.legacy_allow_remote = None;
                }
                record.instance.clone_from(&source.instance);
                record.model_ids.clone_from(&source.model_ids);
                record.connection.clone_from(&source.connection);
                dirty = true;
            }
        }
        for (index, present) in seen.into_iter().enumerate() {
            let record = &mut self.records[index];
            if record.revoked {
                dirty |= record.config.legacy_allow_remote.take().is_some();
            } else if !present {
                self.revoke(index)?;
                dirty = true;
            }
        }
        Ok((assignments, dirty))
    }

    fn revoke(&mut self, index: usize) -> Result<(), String> {
        let revision = self.next_revision()?;
        let record = &mut self.records[index];
        record.revision = revision;
        record.revoked = true;
        record.config.legacy_allow_remote = None;
        record.config.access_token.clear();
        Ok(())
    }
}
