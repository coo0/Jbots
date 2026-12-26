//! NAS-specific operations on the shared account directory client.
use super::{AccountClient, AccountSession, DeviceInfo, DirectoryView};
use crate::remote_connect::relay_http::{directory_http_client, directory_nas};
use anyhow::{anyhow, Result};
use serde::Deserialize;

impl AccountClient {
    /// Watch the NAS membership log, not the list of control targets (which
    /// deliberately omits phones). An old NAS must not look like an empty set.
    pub async fn watch_nas_enrollments(
        &self,
        relay_url: &str,
        session: &AccountSession,
        revision: Option<&str>,
    ) -> Result<Option<(String, Vec<String>)>> {
        #[derive(Deserialize)]
        struct Snapshot {
            revision: String,
            revoked_device_ids: Vec<String>,
        }
        let Some(scope) = session.nas_scope.as_ref() else {
            return Ok(None);
        };
        let (http, pinned) = directory_http_client(relay_url, Some(scope))?;
        if pinned.is_none() {
            return Err(anyhow!("NAS directory binding required"));
        }
        let mut url = Self::endpoint(relay_url, "/api/enrollment-revocations")?;
        if let Some(cursor) = revision {
            url.query_pairs_mut().append_pair("revision", cursor);
        }
        let response = http
            .get(url)
            .header("Authorization", Self::auth_header(session))
            .send()
            .await?;
        match response.status().as_u16() {
            404 | 405 => return Ok(None),
            200 => {}
            _ => return Err(Self::into_error(response).await),
        }
        let snapshot: Snapshot = response.json().await?;
        directory_nas(relay_url, Some(scope))?;
        if snapshot.revision.is_empty() || snapshot.revision.len() > 128 {
            return Err(anyhow!("Invalid NAS enrollment revision"));
        }
        Ok(Some((snapshot.revision, snapshot.revoked_device_ids)))
    }

    /// Refresh the NAS directory heartbeat and report this device's inbound setting.
    /// An older NAS ignores the optional query parameter.
    pub async fn report_directory_presence(
        &self,
        relay_url: &str,
        session: &AccountSession,
        remote_control_allowed: Option<bool>,
    ) -> Result<Vec<DeviceInfo>> {
        self.list_directory_devices(
            relay_url,
            session,
            DirectoryView::Hosts,
            remote_control_allowed,
            Some(self.client_version),
        )
        .await
    }

    /// Display only. Older NAS versions ignore `view` and return just hosts.
    pub async fn list_managed_devices(
        &self,
        relay_url: &str,
        session: &AccountSession,
    ) -> Result<Vec<DeviceInfo>> {
        self.list_directory_devices(relay_url, session, DirectoryView::Management, None, None)
            .await
    }

    pub async fn update_device_alias(
        &self,
        relay_url: &str,
        session: &AccountSession,
        device_id: &str,
        device_alias: Option<&str>,
    ) -> Result<()> {
        if !self
            .relay_capabilities(relay_url)
            .await?
            .iter()
            .any(|c| c == "device_alias_v1")
        {
            return Err(anyhow!("Relay does not support device_alias_v1"));
        }
        self.patch_device(
            relay_url,
            session,
            device_id,
            &serde_json::json!({"device_alias": device_alias}),
        )
        .await
    }
}
