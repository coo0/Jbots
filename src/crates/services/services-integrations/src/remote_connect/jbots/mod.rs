//! NAS directory origin and account binding checks.
use anyhow::{anyhow, Result};

/// Read the runtime binding on demand; it can be installed after host startup.
pub(super) fn bound_nas() -> Option<openbitfun_services_core::tls_provider::NasEndpoint> {
    if crate::account_identity::independent_services() {
        openbitfun_services_core::tls_provider::nas_endpoint()
    } else {
        None
    }
}

pub(super) fn nas_directory_base(origin: &str) -> Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(origin)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(anyhow!("Invalid NAS service origin"));
    }
    url.set_path("/directory");
    Ok(url)
}

fn matches_nas_directory(relay_url: &str, directory: &reqwest::Url) -> bool {
    reqwest::Url::parse(relay_url).is_ok_and(|url| {
        url.origin() == directory.origin()
            && url.path().trim_end_matches('/') == directory.path()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

/// Never rewrite a caller's URL: it may accompany credentials issued by a
/// previous directory. A TLS setup failure must not fall back to public roots.
pub(super) fn directory_nas(
    relay_url: &str,
    nas_scope: Option<&reqwest::Url>,
) -> Result<
    Option<(
        openbitfun_services_core::tls_provider::NasEndpoint,
        reqwest::Url,
    )>,
> {
    if nas_scope.is_some_and(|scope| !matches_nas_directory(relay_url, scope)) {
        return Err(anyhow!(
            "NAS directory credential belongs to another directory"
        ));
    }
    let Some(nas) = bound_nas() else {
        if nas_scope.is_some() {
            return Err(anyhow!("NAS directory is no longer bound"));
        }
        return Ok(None);
    };
    let directory = nas_directory_base(&nas.origin)?;
    if !matches_nas_directory(relay_url, &directory) {
        return Err(anyhow!("Account directory does not match the bound NAS"));
    }
    Ok(Some((nas, directory)))
}

/// A bound directory may consume identity tokens only from the same origin.
pub(super) async fn directory_identity_client(
    nas_scope: Option<&reqwest::Url>,
) -> Result<crate::account_identity::AccountIdentityClient> {
    use crate::account_identity::AccountIdentityClient;
    let Some(directory) = nas_scope else {
        return Ok(AccountIdentityClient::from_environment().await?);
    };
    let api = crate::account_identity::account_api();
    let url = reqwest::Url::parse(api.as_ref())
        .map_err(|_| anyhow!("Identity service for the bound NAS is unavailable"))?;
    if url.origin() != directory.origin()
        || url.path() != "/account"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(anyhow!("Identity service does not match the bound NAS"));
    }
    Ok(AccountIdentityClient::new(api).await?)
}

pub(super) async fn directory_identity_account(
    nas_scope: Option<&reqwest::Url>,
) -> Result<Option<String>> {
    let mut identity = directory_identity_client(nas_scope).await?;
    // A same-origin sign-in can replace the local credentials while /me is
    // in flight. Do not accept an answer for the previous credential.
    let token = if nas_scope.is_some() {
        identity.access_token().await?
    } else {
        None
    };
    let account = identity
        .me()
        .await?
        .map(|me| {
            me.user
                .identity_id()
                .ok_or_else(|| anyhow!("Unsupported account identity"))
        })
        .transpose()?;
    if nas_scope.is_some() {
        let latest = directory_identity_client(nas_scope)
            .await?
            .access_token()
            .await?;
        // A rejected refresh cleared the identity. Retire its cached directory
        // session immediately, but never accept a reply for a replacement.
        if account.is_none() && latest.is_none() {
            return Ok(None);
        }
        if latest != token || account.is_none() {
            return Err(anyhow!("Account directory identity changed; try again"));
        }
    }
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nas_directory_rejects_other_origins_and_routes() {
        let directory = nas_directory_base("https://nas.example:8443").unwrap();
        assert_eq!(directory.as_str(), "https://nas.example:8443/directory");
        assert!(matches_nas_directory(
            "https://nas.example:8443/directory/",
            &directory
        ));
        for wrong in [
            "http://nas.example:8443/directory",
            "https://nas.example/directory",
            "https://other.example:8443/directory",
            "https://nas.example:8443/account",
            "https://user@nas.example:8443/directory",
            "https://nas.example:8443/directory?v=1",
        ] {
            assert!(!matches_nas_directory(wrong, &directory), "{wrong}");
            assert!(directory_nas(wrong, Some(&directory)).is_err());
        }
        assert!(nas_directory_base("https://nas.example/not-an-origin").is_err());
        assert!(nas_directory_base("http://nas.example").is_err());
    }
}
