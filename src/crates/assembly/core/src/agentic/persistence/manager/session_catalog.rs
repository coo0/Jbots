//! Host-owned, bounded navigation snapshots. Persisted indexes and their
//! filesystem revisions remain authoritative, including writes by other hosts.

use super::*;
use crate::agentic::jbots_team::guard as team_session_guard;
use openbitfun_services_core::json_store::JsonFileRevision;
use openbitfun_services_core::session::page::{PreparedSessionCatalog, SessionCatalogQuery};
use std::collections::{BTreeSet, HashSet, VecDeque};

const MAX_CATALOGS: usize = 8;
const MAX_CATALOG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub(super) struct CatalogCache {
    entries: VecDeque<CachedCatalog>,
    #[cfg(test)]
    builds: usize,
}

#[derive(Debug, PartialEq, Eq)]
struct CatalogRevision {
    native: Option<JsonFileRevision>,
    internal_sessions: BTreeSet<String>,
    #[cfg(feature = "external-sources")]
    external: Option<JsonFileRevision>,
}

impl CatalogRevision {
    async fn read(root: &Path, persistence: &PersistenceManager) -> OpenBitFunResult<Self> {
        Ok(Self {
            internal_sessions: team_session_guard::internal_session_ids(persistence)?,
            native: JsonFileStore
                .revision(&SessionStorageLayout::new(root).index_path())
                .await
                .map_err(|error| OpenBitFunError::io(error.to_string()))?,
            #[cfg(feature = "external-sources")]
            external: crate::external_session_import::deferred::catalog_revision(root).await?,
        })
    }

    fn cursor_revision(
        &self,
        root: &Path,
        query: &SessionCatalogQuery,
        enabled_sources: Option<&[String]>,
    ) -> String {
        let mut sources = query.sources.iter().collect::<Vec<_>>();
        sources.sort_unstable();
        let mut sort_timestamps = query.sort_timestamps.iter().collect::<Vec<_>>();
        sort_timestamps.sort_unstable_by(|left, right| left.0.cmp(right.0));
        let mut hash = Sha256::new();
        hash.update(format!("{root:?}\n{self:?}\n"));
        hash.update(
            serde_json::to_vec(&(
                &query.workspace_id,
                query.ordering,
                &query.source,
                sources,
                sort_timestamps,
                enabled_sources,
            ))
            .expect("catalog query is serializable"),
        );
        format!("{:x}", hash.finalize())
    }
}

struct CachedCatalog {
    root: PathBuf,
    query: SessionCatalogQuery,
    enabled_sources: Option<Vec<String>>,
    revision: CatalogRevision,
    prepared: PreparedSessionCatalog,
    native_ids: HashSet<String>,
    bytes: u64,
}

impl CachedCatalog {
    fn has_missing_native_entry(&self, page: &SessionMetadataPage) -> bool {
        let layout = SessionStorageLayout::new(&self.root);
        page.sessions.iter().any(|metadata| {
            self.native_ids.contains(&metadata.session_id)
                && !layout.metadata_path(&metadata.session_id).exists()
        })
    }
}

impl PersistenceManager {
    /// Used by legacy directory callers and by the cached path when an index
    /// revision cannot be used. Filter before counting, grouping or paging.
    pub(super) async fn list_team_aware_uncached_catalog_page(
        &self,
        workspace: &Path,
        cursor: Option<&str>,
        limit: usize,
        query: Option<&SessionCatalogQuery>,
        enabled_sources: Option<&[String]>,
    ) -> OpenBitFunResult<SessionMetadataPage> {
        let root = self.project_sessions_dir(workspace);
        let store = self.session_metadata_store(workspace);
        let layout = SessionStorageLayout::new(&root);
        let mut rebuilt = false;
        loop {
            let native = store
                .list_indexed_metadata()
                .await
                .map_err(Self::session_metadata_store_error)?;
            let native_ids = native
                .iter()
                .map(|row| row.session_id.clone())
                .collect::<HashSet<_>>();
            let (mut metadata, warning) = self
                .merge_catalog_metadata(&root, native, enabled_sources)
                .await?;
            self.retain_team_catalog_sessions(&mut metadata)?;
            let mut page = PreparedSessionCatalog::new(metadata, query).page(cursor, limit);
            if !rebuilt
                && page.sessions.iter().any(|row| {
                    native_ids.contains(&row.session_id)
                        && !layout.metadata_path(&row.session_id).exists()
                })
            {
                store
                    .rebuild_index()
                    .await
                    .map_err(Self::session_metadata_store_error)?;
                rebuilt = true;
                continue;
            }
            page.discovery_warnings.extend(warning);
            return Ok(page);
        }
    }

    pub(crate) fn retain_team_catalog_sessions(
        &self,
        metadata: &mut Vec<SessionMetadata>,
    ) -> OpenBitFunResult<()> {
        let internal = team_session_guard::internal_session_ids(self)?;
        retain_visible_sessions(metadata, &internal);
        Ok(())
    }

    async fn merge_catalog_metadata(
        &self,
        _root: &Path,
        native: Vec<SessionMetadata>,
        _enabled_sources: Option<&[String]>,
    ) -> OpenBitFunResult<(Vec<SessionMetadata>, Option<String>)> {
        #[cfg(feature = "external-sources")]
        {
            use crate::external_session_import::deferred;
            match deferred::has_references(_root).await {
                Ok(true) => {
                    let mut metadata = deferred::merge_metadata(_root, native).await?;
                    deferred::tracking::retain_enabled_sources(&mut metadata, _enabled_sources);
                    return Ok((metadata, None));
                }
                Ok(false) => (),
                Err(error) => {
                    warn!("External session references could not be paged: {error}");
                    return Ok((native, Some("External session index could not be read; existing native sessions remain available".into())));
                }
            }
        }
        Ok((native, None))
    }

    #[cfg(test)]
    pub(crate) async fn session_catalog_build_count_for_test(&self) -> usize {
        self.catalog_cache.lock().await.builds
    }

    pub(super) async fn list_cached_session_catalog_page(
        &self,
        workspace: &Path,
        cursor: Option<&str>,
        limit: usize,
        query: &SessionCatalogQuery,
        enabled_sources: Option<&[String]>,
    ) -> OpenBitFunResult<SessionMetadataPage> {
        let root = self.project_sessions_dir(workspace);
        // Serialize builds so simultaneous startup/expansion requests do not
        // parse and sort the same version twice.
        let mut cache = self.catalog_cache.lock().await;
        let mut before = match CatalogRevision::read(&root, self).await {
            Ok(revision) => revision,
            Err(_) => {
                // Withdraw the query acknowledgement so clients restart their
                // legacy traversal instead of mixing an unversioned page in.
                return self
                    .list_team_aware_uncached_catalog_page(
                        workspace,
                        cursor,
                        limit,
                        None,
                        enabled_sources,
                    )
                    .await;
            }
        };
        let mut rebuild = false;
        if let Some(index) = cache.entries.iter().position(|entry| {
            entry.root == root
                && entry.query == *query
                && entry.enabled_sources.as_deref() == enabled_sources
        }) {
            let entry = cache.entries.remove(index).expect("located catalog");
            if entry.revision == before {
                let page = entry.prepared.page(cursor, limit);
                if !entry.has_missing_native_entry(&page) {
                    cache.entries.push_back(entry);
                    return Ok(page);
                }
                rebuild = true;
            }
        }
        // Superseded versions cannot be reused by another query either.
        cache
            .entries
            .retain(|entry| entry.root != root || entry.revision == before);
        let store = self.session_metadata_store(workspace);
        if rebuild {
            store
                .rebuild_index()
                .await
                .map_err(Self::session_metadata_store_error)?;
        }
        let (native, native_revision) = store
            .indexed_metadata_snapshot()
            .await
            .map_err(Self::session_metadata_store_error)?;
        before.native = native_revision;
        let native_ids = native
            .iter()
            .map(|entry| entry.session_id.clone())
            .collect();
        let (mut metadata, discovery_warning) = self
            .merge_catalog_metadata(&root, native, enabled_sources)
            .await?;
        retain_visible_sessions(&mut metadata, &before.internal_sessions);
        // Account for owned metadata plus lookup tables; oversized projections
        // can still serve a page without occupying the persistent cache.
        let bytes = serde_json::to_vec(&metadata)
            .map(|bytes| bytes.len() as u64 * 2)
            .unwrap_or(MAX_CATALOG_BYTES + 1)
            .saturating_add(
                (metadata.len() * (std::mem::size_of::<SessionMetadata>() + 128)) as u64,
            );
        // Do not acknowledge query pagination when external discovery could
        // not establish the complete catalog.
        let cacheable = discovery_warning.is_none();
        let prepared = PreparedSessionCatalog::new(metadata, cacheable.then_some(query))
            .with_revision(before.cursor_revision(&root, query, enabled_sources));
        #[cfg(test)]
        {
            cache.builds += 1;
        }
        let entry = CachedCatalog {
            root,
            query: query.clone(),
            enabled_sources: enabled_sources.map(<[String]>::to_vec),
            revision: before,
            prepared,
            native_ids,
            bytes,
        };
        let mut page = entry.prepared.page(cursor, limit);
        page.discovery_warnings.extend(discovery_warning);
        if entry.has_missing_native_entry(&page) {
            // The index may have been stale before this cache existed. Repair
            // through its IO owner, then let the next request cache that version.
            store
                .rebuild_index()
                .await
                .map_err(Self::session_metadata_store_error)?;
            let mut repaired = self
                .list_team_aware_uncached_catalog_page(
                    workspace,
                    None,
                    limit,
                    Some(query),
                    enabled_sources,
                )
                .await?;
            repaired.catalog_reset = cursor.is_some();
            return Ok(repaired);
        }
        if cacheable
            && page.catalog_query.is_some()
            && bytes <= MAX_CATALOG_BYTES
            && CatalogRevision::read(&entry.root, self)
                .await
                .is_ok_and(|after| after == entry.revision)
        {
            while cache.entries.len() >= MAX_CATALOGS
                || cache
                    .entries
                    .iter()
                    .map(|entry| entry.bytes)
                    .sum::<u64>()
                    .saturating_add(bytes)
                    > MAX_CATALOG_BYTES
            {
                cache.entries.pop_front();
            }
            cache.entries.push_back(entry);
        }
        Ok(page)
    }
}

fn retain_visible_sessions(metadata: &mut Vec<SessionMetadata>, internal: &BTreeSet<String>) {
    metadata.retain(|row| {
        !internal.contains(&row.session_id)
            && !team_session_guard::provisioned_member(&row.session_id, row.created_by.as_deref())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_member_is_excluded_before_pagination_and_counts() {
        let mut rows = ["member-after-transfer", "lead", "ordinary"]
            .into_iter()
            .map(|id| SessionMetadata::new(id.into(), id.into(), "Standard".into(), "model".into()))
            .collect();
        retain_visible_sessions(&mut rows, &BTreeSet::from(["member-after-transfer".into()]));
        let catalog = PreparedSessionCatalog::new(rows, None);
        let first = catalog.page(None, 1);
        assert_eq!(first.total_top_level_count, 2);
        assert_eq!(first.sessions[0].session_id, "lead");
        let second = catalog.page(first.next_cursor.as_deref(), 1);
        assert_eq!(second.sessions[0].session_id, "ordinary");
    }
}
