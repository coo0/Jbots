use super::{refusal, transport, Directory, DirectoryDevice};
use serde::Deserialize;

impl Directory {
    pub(crate) async fn rename_self(
        &self,
        token: &str,
        id: &str,
        alias: Option<&str>,
    ) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Info {
            capabilities: Vec<String>,
        }
        let info: Info = self.json(self.http.get(self.url("/api/info"))).await?;
        if !info.capabilities.iter().any(|c| c == "device_alias_v1") {
            return Err("unsupported: device alias unavailable".into());
        }
        let response = self
            .http
            .patch(self.url(&format!("/api/devices/{id}")))
            .bearer_auth(token)
            .json(&serde_json::json!({"device_alias": alias}))
            .send()
            .await
            .map_err(|e| transport("The device directory", e))?;
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(refusal("The device directory", response).await);
        }
        Ok(())
    }

    /// Management inventory, not a source of dial candidates. Legacy rows are returned unchanged.
    pub(crate) async fn management_devices(
        &self,
        token: &str,
    ) -> Result<(bool, Vec<DirectoryDevice>), String> {
        let response = Self::send(
            self.reported_devices_request(token, "?view=management")
                .await,
        )
        .await?;
        let supported = response
            .headers()
            .get("x-jbots-device-directory")
            .is_some_and(|value| value.as_bytes() == b"1");
        Ok((supported, Self::decode(response).await?))
    }
}
