//! A binding becomes visible to Link only after the sealed record is durable.
use super::*;
use crate::nas;
use openbitfun_product_domains::account::is_device_group_account_id;

impl account::DirectoryLogin {
    pub(super) fn check_nas_token(&self) -> Result<(), String> {
        if self.token.trim().is_empty() {
            return Err("unavailable: NAS returned an empty directory token".into());
        }
        Ok(())
    }
}

// Inventory has no routing fields and never contributes to Link discovery.
fn management_rows(own: &str, full: bool, devices: &[account::DirectoryDevice]) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    devices
        .iter()
        .filter_map(|device| {
            let id = device.device_id.as_str();
            let host = matches!(
                device.device_kind.as_deref(),
                None | Some("desktop" | "cli")
            );
            if id.trim().is_empty() || (!full && (!host || id == own)) || !seen.insert(id) {
                return None;
            }
            let factor = if device.device_kind.as_deref() == Some("mobile") {
                device
                    .device_form_factor
                    .as_deref()
                    .filter(|v| matches!(*v, "phone" | "tablet"))
                    .or_else(|| {
                        if id == own {
                            crate::device::form_factor()
                        } else {
                            None
                        }
                    })
            } else {
                None
            };
            Some(json!({
                "deviceId": id,
                "name": device.display_name(),
                "kind": device.device_kind,
                "os": device.device_os,
                "version": device.client_version,
                "versionCode": device.client_version_code,
                "formFactor": factor,
                "online": device.directory_online,
                "remoteControlAllowed": device.remote_control_allowed.filter(|_| host),
            }))
        })
        .collect()
}

impl Controller {
    pub(crate) async fn nas_inventory(&self) -> Result<Value, String> {
        let generation = lock(&self.discovery).clone();
        // Serialize with rename, renewal and rebind through the local alias commit.
        let _session = self.pending.lock().await;
        self.ensure_current(&generation)?;
        let (id, account) = self.signed_in().await?;
        let (full, devices) = self
            .directory_request(|directory, token| async move {
                directory.management_devices(&token).await
            })
            .await?;
        let mut view = account_json(&id, &account);
        if full {
            let own = devices
                .iter()
                .find(|row| row.device_id == id)
                .ok_or("unavailable: current device missing from NAS inventory")?;
            let alias = own
                .device_alias
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if alias != account.device_alias.as_deref() {
                view = self.commit_alias(alias).await?;
            }
        }
        let mut rows = management_rows(&id, full, &devices);
        if !full {
            rows.insert(
                0,
                json!({"deviceId":id, "name":view["deviceName"], "kind":"mobile",
                "os":"Android", "formFactor":crate::device::form_factor(), "online":null, "remoteControlAllowed":null}),
            );
        }
        #[cfg(target_os = "android")]
        if let Some(own) = rows.iter_mut().find(|row| row["deviceId"] == id) {
            // The installed version is authoritative for this device even on an old NAS.
            let (version, code) = crate::android_update::installed_version().await;
            if let Some(version) = version {
                own["version"] = json!(version);
            }
            if let Some(code) = code {
                own["versionCode"] = json!(code.to_string());
            }
        }
        Ok(json!({"full":full, "account":view, "devices":rows}))
    }

    pub(super) fn nas_clients(account: &AccountRecord) -> Result<(AuthApi, Directory), String> {
        nas::clients(
            account
                .nas
                .as_ref()
                .ok_or("unavailable: missing NAS binding")?,
        )
    }

    pub(super) fn restore_pin(
        record: &Record,
        problem: Option<&str>,
    ) -> Result<Option<NasEndpoint>, String> {
        if let Some(problem) = problem {
            return Err(problem.to_owned());
        }
        let Some(account) = &record.account else {
            return Ok(None);
        };
        if !is_device_group_account_id(&account.user_id)
            || account.tokens.access_token.is_empty()
            || account.tokens.refresh_token.is_empty()
            || account.directory_token.is_empty()
            || crypto::decode_secret(&account.device_secret).is_err()
        {
            return Err("unavailable: invalid stored NAS identity".into());
        }
        Self::nas_clients(account)?;
        Ok(account.nas.clone())
    }

    pub(crate) async fn bind_nas(
        self: &Arc<Self>,
        address: &str,
        password: &str,
    ) -> Result<Value, String> {
        let _session = self
            .pending
            .try_lock()
            .map_err(|_| "unavailable: binding in progress")?;
        let mut record = self.record.lock().await;
        if record.account.is_some() {
            return Err("unavailable: sign out before rebinding".into());
        }
        self.finish_nas_cleanup(&mut record)?;
        // Check Keystore before consuming a one-time binding. Keep the same device key
        // across a lost registration reply, without retaining a password or ticket.
        let registration = record
            .registration
            .get_or_insert_with(|| Registration {
                secret: crypto::encode_secret(&crypto::generate_secret()),
                request_id: crypto::new_device_id(),
            })
            .clone();
        self.save(&record).await?;
        let (endpoint, tokens) = nas::join(address, password, &self.device_name).await?;
        let (auth, directory) = nas::clients(&endpoint)?;
        let me = auth.me(&tokens.access_token).await?;
        if !is_device_group_account_id(&me.user.account_id) {
            return Err("unavailable: invalid NAS device group".into());
        }
        let public = crypto::public_key_base64(&crypto::decode_secret(&registration.secret)?);
        let login = directory
            .login(
                &tokens.access_token,
                &record.device_id,
                &self.device_name,
                &public,
                &registration.request_id,
            )
            .await?;
        login.check_nas_token()?;
        if login.user_id != me.user.account_id {
            return Err("unavailable: NAS directory identity mismatch".into());
        }
        let account = AccountRecord {
            user_id: login.user_id,
            email: None,
            login: Some(me.user.login),
            device_secret: registration.secret,
            tokens,
            directory_token: login.token,
            nas: Some(endpoint.clone()),
            device_alias: None,
        };
        let result = account_json(&record.device_id, &account);
        let next = Record {
            account: Some(account),
            registration: None,
            ..record.clone()
        };
        self.save(&next).await?;
        *record = next;
        *lock(&self.pin) = Some(endpoint);
        self.close_all();
        drop(record);
        self.start_link();
        Ok(result)
    }

    pub(crate) async fn rename_nas(&self, name: &str) -> Result<Value, String> {
        let generation = lock(&self.discovery).clone();
        let _session = self.pending.lock().await;
        self.ensure_current(&generation)?;
        let (id, _) = self.signed_in().await?;
        let name = name.trim();
        if name.len() > 256 || name.chars().any(char::is_control) {
            return Err("unavailable: invalid alias (nas_alias_invalid)".into());
        }
        let alias = (!name.is_empty()).then_some(name);
        self.directory_request(|directory, token| {
            let id = &id;
            async move { directory.rename_self(&token, id, alias).await }
        })
        .await?;
        self.commit_alias(alias).await
    }

    async fn commit_alias(&self, alias: Option<&str>) -> Result<Value, String> {
        let mut record = self.record.lock().await;
        let mut next = record.clone();
        let account = next.account.as_mut().ok_or("signed_out: no binding")?;
        account.device_alias = alias.map(str::to_owned);
        let view = account_json(&next.device_id, account);
        self.save(&next)
            .await
            .map_err(|_| "unavailable: alias not stored (nas_alias_store)")?;
        *record = next;
        Ok(view)
    }

    // Only retry an explicit sign-out, never rotate keys for a fresh registration.
    fn finish_nas_cleanup(&self, record: &mut Record) -> Result<(), String> {
        if !record.cleanup_pending {
            return Ok(());
        }
        // Persist the signed-out state before key rotation. Even if storage is
        // full, still attempt revocation and removal of the old binding.
        let pending = serde_json::to_vec(record).map_err(|e| e.to_string())?;
        if self.store.save(&pending).is_err() {
            log::warn!("Could not persist pending NAS sign-out cleanup");
        }
        let mut clean = record.clone();
        clean.cleanup_pending = false;
        let bytes = serde_json::to_vec(&clean).map_err(|e| e.to_string())?;
        if let Err(error) = self.store.save_signed_out(&bytes) {
            // Removal may have succeeded while key rotation failed.
            if self.store.save(&pending).is_err() {
                log::warn!("Could not restore pending NAS sign-out cleanup");
            }
            return Err(error);
        }
        record.cleanup_pending = false;
        Ok(())
    }

    pub(crate) async fn sign_out(&self) -> Result<(), String> {
        let _session = self.pending.lock().await;
        let mut record = self.record.lock().await;
        let Some(account) = record.account.take() else {
            return self.finish_nas_cleanup(&mut record);
        };
        *lock(&self.pin) = None;
        self.close_all();
        record.cleanup_pending = true;
        let saved = self.finish_nas_cleanup(&mut record);
        drop(record);
        // A new binding must never inherit a previous group's node or relay-only fallback.
        let previous = lock(&self.link).take();
        if let Some(link) = previous {
            link.shutdown().await;
        }
        *lock(&self.joined_at) = None;
        let revoked = tokio::time::timeout(Duration::from_secs(8), async {
            let Ok((auth, directory)) = Self::nas_clients(&account) else {
                return false;
            };
            let directory_ok = directory.logout(&account.directory_token).await;
            auth.logout(&account.tokens.access_token).await && directory_ok
        })
        .await;
        saved?;
        if !matches!(revoked, Ok(true)) {
            return Err("network: NAS remote revocation unconfirmed".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nas_rejects_empty_directory_tokens() {
        for token in ["", " \t", "valid"] {
            let login = account::DirectoryLogin {
                token: token.into(),
                user_id: "device-group".into(),
            };
            assert_eq!(login.check_nas_token().is_ok(), token == "valid");
        }
    }

    #[test]
    fn nas_inventory_distinguishes_presence_from_permissions() {
        let devices: Vec<account::DirectoryDevice> = serde_json::from_value(json!([
            {"device_id":"self","device_kind":"mobile","device_os":"Android","device_alias":" Tab ","device_form_factor":"tablet","client_version":"2.0.7","client_version_code":"17"},
            {"device_id":"self","device_kind":"mobile"},
            {"device_id":"other","device_kind":"mobile","device_name":"Tab","device_form_factor":"future","online":false,"remote_control_allowed":true},
            {"device_id":"pc","device_kind":"desktop","directory_online":false,"remote_control_allowed":true},
            {"device_id":"watch","device_kind":"watch","directory_online":true}
        ])).unwrap();
        let rows = management_rows("self", true, &devices);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["name"], "Tab");
        assert_eq!(rows[0]["os"], "Android");
        assert_eq!(rows[0]["formFactor"], "tablet");
        assert_eq!(rows[0]["version"], "2.0.7");
        assert_eq!(rows[0]["versionCode"], "17");
        assert_eq!(rows[1]["versionCode"], Value::Null);
        assert_eq!(rows[1]["formFactor"], Value::Null);
        assert_eq!(rows[1]["online"], Value::Null);
        assert_eq!(rows[1]["remoteControlAllowed"], Value::Null);
        assert_eq!(rows[2]["online"], false);
        assert_eq!(rows[2]["remoteControlAllowed"], true);
        assert_eq!(rows[3]["online"], true);
        assert_eq!(
            management_rows("self", false, &devices),
            vec![rows[2].clone()]
        );
    }
    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Vec<u8>>>, Arc<std::sync::atomic::AtomicBool>);
    impl SecretStore for Memory {
        fn load(&self) -> Result<Option<Vec<u8>>, String> {
            Ok(Some(lock(&self.0).clone()))
        }
        fn save(&self, bytes: &[u8]) -> Result<(), String> {
            *lock(&self.0) = bytes.to_vec();
            Ok(())
        }
        fn save_signed_out(&self, bytes: &[u8]) -> Result<(), String> {
            if self.1.load(Ordering::Relaxed) {
                let pending: Value = serde_json::from_slice(&lock(&self.0)).unwrap();
                assert!(pending["account"].is_null());
                assert_eq!(pending["cleanupPending"], true);
                lock(&self.0).clear();
                return Err("cleanup failed".into());
            }
            self.save(bytes)
        }
        fn kind(&self) -> &'static str {
            "memory"
        }
    }

    #[tokio::test]
    async fn nas_restores_only_pinned_accounts_and_clears_locally_offline() {
        openbitfun_services_core::tls_provider::ensure_ring_crypto_provider();
        let cfg = Config::from_environment(PathBuf::new());
        assert!(cfg.auth_url.is_empty() && cfg.directory_url.is_empty());
        let store = Memory::default();
        let load = || Controller::load(cfg.clone(), Box::new(store.clone()));
        let mut record = json!({"deviceId":crypto::new_device_id(), "account":{
            "userId":format!("jbots-{}", crypto::new_device_id()),"login":"JBots-test",
            "deviceSecret":crypto::encode_secret(&crypto::generate_secret()),
            "directoryToken":"private-directory", "tokens":{
                "accessToken":"private-access","refreshToken":"private-refresh",
                "accessExpiresAt":account::now_secs()+600,"refreshExpiresAt":account::now_secs()+900
            }
        }});
        for invalid in [b"{".to_vec(), serde_json::to_vec(&record).unwrap()] {
            store.save(&invalid).unwrap();
            assert!(load().is_err());
            assert_eq!(*lock(&store.0), invalid);
        }
        let leaf = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let pin = NasEndpoint {
            origin: "https://127.0.0.1:0".into(),
            cert: leaf.cert.der().to_vec(),
        };
        record["account"]["nas"] = json!(pin);
        store.save(&serde_json::to_vec(&record).unwrap()).unwrap();
        let phone = load().unwrap();
        assert!(phone.start_github().await.is_err());
        let session = LinkSession::new(&phone);
        assert!(phone
            .open_tcp_tunnel(crypto::new_device_id(), 48011)
            .await
            .unwrap_err()
            .starts_with("unsupported:"));
        assert_eq!(session.pinned_nas(), Some(pin));
        assert!(!session.allow_file_cache());
        let identity = session.identity().await.unwrap();
        session.access_token().await.unwrap();
        let stale = session.credentials_rejected(&identity);
        let previous = lock(&phone.discovery).clone();
        session.credentials_rejected(&identity).await;
        assert!(phone.ensure_current(&previous).is_err());
        let discovery = lock(&phone.discovery).clone();
        session.access_token().await.unwrap();
        stale.await;
        phone.ensure_current(&discovery).unwrap();
        let view = phone.restore().await;
        assert_eq!(view["accountId"], record["account"]["userId"]);
        assert_eq!(view["nasOrigin"], record["account"]["nas"]["origin"]);
        assert_eq!(view["deviceName"], phone.device_name);
        assert!(phone
            .rename_nas(&"界".repeat(86))
            .await
            .unwrap_err()
            .contains("nas_alias_invalid"));
        assert!(phone.rename_nas("A\nB").await.is_err());
        assert!(phone.rename_nas("offline").await.is_err());
        assert_eq!(
            load().unwrap().restore().await["deviceName"],
            phone.device_name
        );
        phone.commit_alias(Some("平板")).await.unwrap();
        assert_eq!(load().unwrap().restore().await["deviceName"], "平板");
        phone.commit_alias(None).await.unwrap();
        assert_eq!(
            load().unwrap().restore().await["deviceName"],
            phone.device_name
        );
        phone.commit_alias(Some("old binding")).await.unwrap();
        assert!(view.get("nas").is_none() && view.get("cert").is_none());
        assert!(!view.to_string().contains("private-"));
        assert_eq!(
            phone.sign_out().await.unwrap_err(),
            "network: NAS remote revocation unconfirmed"
        );
        assert!(phone.ensure_current(&discovery).is_err());
        assert!(session.pinned_nas().is_none());
        assert!(load().unwrap().restore().await.is_null());
        let saved: Value = serde_json::from_slice(&lock(&store.0)).unwrap();
        assert_eq!(saved["deviceId"], record["deviceId"]);
        assert!(saved["account"].is_null());

        store.save(&serde_json::to_vec(&record).unwrap()).unwrap();
        let retry = load().unwrap();
        store.1.store(true, Ordering::Relaxed);
        for _ in 0..2 {
            assert_eq!(retry.sign_out().await.unwrap_err(), "cleanup failed");
            assert!(retry.restore().await.is_null());
        }
        assert_eq!(retry.bind_nas("", "").await.unwrap_err(), "cleanup failed");
        let retry = load().unwrap();
        assert!(retry.restore().await.is_null());
        assert_eq!(retry.bind_nas("", "").await.unwrap_err(), "cleanup failed");
        store.1.store(false, Ordering::Relaxed);
        retry.sign_out().await.unwrap();
        let saved: Value = serde_json::from_slice(&lock(&store.0)).unwrap();
        assert_eq!(saved["deviceId"], record["deviceId"]);
        assert!(saved.get("cleanupPending").is_none());
        assert!(load().unwrap().restore().await.is_null());
    }
}
