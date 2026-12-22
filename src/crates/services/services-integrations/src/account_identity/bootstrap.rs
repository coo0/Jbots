//! Authenticates the NAS certificate and sign-in ticket before any HTTPS request.
use super::{flow::AccessKeyAuthStart, local_error, MarketClientError};
use openbitfun_services_core::tls_provider::NasEndpoint;
use reqwest::Url;
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305},
    pbkdf2,
};
use serde::{de::DeserializeOwned, Deserialize};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{num::NonZeroU32, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const VERSION: [u8; 4] = *b"JB02";
const JOIN_TIMEOUT: Duration = Duration::from_secs(15);
const PBKDF2_ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const MESSAGE_LEN: usize = 33;
const SALT_LEN: usize = 16;
const MAX_GROUPS: usize = 32;
const MAX_NAME_BYTES: usize = 320;
const MAX_REPLY_BYTES: usize = 16_384;

#[derive(Deserialize)]
struct JoinReply<T> {
    cert: Vec<u8>,
    start: T,
}

pub(super) async fn join(
    address: &str,
    password: &str,
    name: &str,
) -> Result<(NasEndpoint, AccessKeyAuthStart), MarketClientError> {
    join_with_start(address, password, name).await
}

fn parse_address(address: &str) -> Option<(Url, u16)> {
    // Reject syntax the URL parser could reinterpret or silently normalize away.
    if address.chars().any(|ch| {
        ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '\\' | '@' | '?' | '#' | '%')
    }) {
        return None;
    }
    let (host, port) = address.rsplit_once(':')?;
    if host.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if !(host.starts_with('[') && host.ends_with(']'))
        && host.bytes().any(|byte| {
            byte.is_ascii() && !byte.is_ascii_alphanumeric() && !matches!(byte, b'-' | b'.' | b'_')
        })
    {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    if port == 0 {
        return None;
    }
    let url = Url::parse(&format!("https://{address}")).ok()?;
    Some((url, port))
}

fn valid_password(password: &str) -> bool {
    (6..=256).contains(&password.chars().take(257).count()) && !password.contains(['\r', '\n'])
}

fn handshake_failed() -> MarketClientError {
    local_error(
        "nas_handshake_failed",
        "Could not complete the NAS binding handshake. Check the address and binding password.",
    )
}

async fn join_with_start<T: DeserializeOwned>(
    address: &str,
    password: &str,
    name: &str,
) -> Result<(NasEndpoint, T), MarketClientError> {
    let (url, port) = parse_address(address).ok_or_else(|| {
        local_error(
            "invalid_nas_address",
            "Enter a NAS address as host:port (use brackets for IPv6).",
        )
    })?;
    if !valid_password(password) {
        return Err(local_error(
            "invalid_nas_password",
            "The binding password must have 6 to 256 characters and no line breaks.",
        ));
    }
    if !(1..=MAX_NAME_BYTES).contains(&name.len()) {
        return Err(local_error(
            "invalid_nas_device_name",
            "The device name must occupy 1 to 320 UTF-8 bytes.",
        ));
    }
    let host = url.host_str().ok_or_else(handshake_failed)?;
    // URL hosts retain IPv6 brackets; socket resolution takes a bare host.
    let host = host.trim_matches(['[', ']']);
    let reply = timeout(JOIN_TIMEOUT, exchange(host, port, password, name))
        .await
        .map_err(|_| {
            local_error(
                "nas_handshake_timeout",
                "The NAS binding handshake timed out.",
            )
        })??;
    Ok((
        NasEndpoint {
            origin: url.origin().ascii_serialization(),
            cert: reply.cert,
        },
        reply.start,
    ))
}

async fn exchange<T: DeserializeOwned>(
    host: &str,
    port: u16,
    password: &str,
    name: &str,
) -> Result<JoinReply<T>, MarketClientError> {
    let mut stream = TcpStream::connect((host, port)).await.map_err(|_| {
        local_error(
            "nas_unavailable",
            "Could not connect to the NAS binding service.",
        )
    })?;
    stream
        .write_all(&VERSION)
        .await
        .map_err(|_| handshake_failed())?;
    let mut salt = [0; SALT_LEN];
    stream
        .read_exact(&mut salt)
        .await
        .map_err(|_| handshake_failed())?;
    let count = usize::from(stream.read_u8().await.map_err(|_| handshake_failed())?);
    if !(1..=MAX_GROUPS).contains(&count) {
        return Err(handshake_failed());
    }
    let mut peers = vec![[0; MESSAGE_LEN]; count];
    for peer in &mut peers {
        stream
            .read_exact(peer)
            .await
            .map_err(|_| handshake_failed())?;
    }

    let password = password.to_owned();
    let name = name.to_owned();
    let records = tokio::task::spawn_blocking(move || {
        let mut derived = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            PBKDF2_ROUNDS,
            &salt,
            password.as_bytes(),
            &mut derived,
        );
        let material = Password::new(&derived);
        let device = Identity::new(b"JBots-device-v1");
        let relay = Identity::new(b"JBots-relay-v1");
        peers
            .into_iter()
            .map(|peer| {
                let (state, mut message) =
                    Spake2::<Ed25519Group>::start_a(&material, &device, &relay);
                let secret = state.finish(&peer).map_err(|_| handshake_failed())?;
                let key = LessSafeKey::new(
                    UnboundKey::new(&CHACHA20_POLY1305, &secret).map_err(|_| handshake_failed())?,
                );
                // Each group has a fresh key and one record per direction.
                let mut record = name.as_bytes().to_vec();
                key.seal_in_place_append_tag(
                    Nonce::assume_unique_for_key([0; 12]),
                    Aad::from(VERSION),
                    &mut record,
                )
                .map_err(|_| handshake_failed())?;
                let len = u16::try_from(record.len()).map_err(|_| handshake_failed())?;
                message.extend_from_slice(&len.to_be_bytes());
                message.extend_from_slice(&record);
                Ok((message, key))
            })
            .collect::<Result<Vec<_>, MarketClientError>>()
    })
    .await
    .map_err(|_| handshake_failed())??;

    for (message, _) in &records {
        stream
            .write_all(message)
            .await
            .map_err(|_| handshake_failed())?;
    }

    let index = usize::from(stream.read_u8().await.map_err(|_| handshake_failed())?);
    let (_, key) = records
        .into_iter()
        .nth(index)
        .ok_or_else(handshake_failed)?;
    let len = stream.read_u16().await.map_err(|_| handshake_failed())? as usize;
    if !(CHACHA20_POLY1305.tag_len()..=MAX_REPLY_BYTES).contains(&len) {
        return Err(handshake_failed());
    }
    let mut record = vec![0; len];
    stream
        .read_exact(&mut record)
        .await
        .map_err(|_| handshake_failed())?;
    let clear = key
        .open_in_place(
            Nonce::assume_unique_for_key([1; 12]),
            Aad::from(VERSION),
            &mut record,
        )
        .map_err(|_| handshake_failed())?;
    serde_json::from_slice(clear).map_err(|_| handshake_failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_identity::{DesktopAuthPollRequest, DesktopAuthPollResponse, MarketMe};

    #[test]
    fn nas_address_normalizes_an_explicit_https_authority() {
        for (address, origin, expected_port) in [
            ("NAS.Example:8443", "https://nas.example:8443", 8443),
            ("bücher.example:443", "https://xn--bcher-kva.example", 443),
            ("127.0.0.1:443", "https://127.0.0.1", 443),
            ("[2001:0db8::1]:8443", "https://[2001:db8::1]:8443", 8443),
        ] {
            let (url, port) = parse_address(address).expect("valid NAS address");
            assert_eq!(url.origin().ascii_serialization(), origin);
            assert_eq!(port, expected_port);
        }
    }

    #[test]
    fn nas_address_rejects_non_authorities_and_invalid_ports() {
        for address in [
            "nas.example",
            ":443",
            "nas.example:",
            "nas.example:0",
            "nas.example:65536",
            "nas.example:+443",
            "https://nas.example:443",
            "nas.example:443/",
            "nas.example:443/../",
            "nas.example\\path:443",
            "user:pass@nas.example:443",
            "@nas.example:443",
            "nas.example:443?",
            "nas.example:443#",
            "%6eas.example:443",
            "nas\".example:443",
            " nas.example:443",
            "nas.example:443\n",
            "nas.\texample:443",
            "::1:443",
            "[::1:443",
            "[nas.example]:443",
            "[fe80::1%25eth0]:443",
        ] {
            assert!(parse_address(address).is_none(), "accepted {address:?}");
        }
    }

    #[test]
    fn nas_password_limits_count_characters_without_trimming() {
        assert!(valid_password(" abcd "));
        assert!(valid_password(&"密".repeat(256)));
        assert!(!valid_password(&"密".repeat(5)));
        assert!(!valid_password(&"密".repeat(257)));
        assert!(!valid_password("abcdef\n"));
        assert!(!valid_password("abcdef\r"));
    }

    const TEST_PASSWORD: &str = "fixture password";
    const TEST_NAME: &str = "JBots fixture device";

    async fn multigroup_fixture(
        index: u8,
        reply_key: usize,
    ) -> Result<(NasEndpoint, u8), MarketClientError> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut version = [0; 4];
            stream.read_exact(&mut version).await.unwrap();
            assert_eq!(&version, b"JB02");
            let salt = [9; 16];
            let mut material = [0; 32];
            pbkdf2::derive(
                pbkdf2::PBKDF2_HMAC_SHA256,
                NonZeroU32::new(600_000).unwrap(),
                &salt,
                TEST_PASSWORD.as_bytes(),
                &mut material,
            );
            stream.write_all(&salt).await.unwrap();
            stream.write_u8(3).await.unwrap();
            let mut states = Vec::new();
            for _ in 0..3 {
                // Even with identical material, each slot must use a fresh exchange.
                let (state, message) = Spake2::<Ed25519Group>::start_b(
                    &Password::new(&material),
                    &Identity::new(b"JBots-device-v1"),
                    &Identity::new(b"JBots-relay-v1"),
                );
                stream.write_all(&message).await.unwrap();
                states.push(state);
            }

            let mut messages = Vec::new();
            let mut keys = Vec::new();
            for state in states {
                let mut message = [0; 33];
                stream.read_exact(&mut message).await.unwrap();
                assert!(
                    !messages.contains(&message),
                    "client reused a SPAKE2 message"
                );
                messages.push(message);
                let secret = state.finish(&message).unwrap();
                let key = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &secret).unwrap());
                let len = usize::from(stream.read_u16().await.unwrap());
                assert_eq!(len, TEST_NAME.len() + CHACHA20_POLY1305.tag_len());
                let mut record = vec![0; len];
                stream.read_exact(&mut record).await.unwrap();
                let clear = key
                    .open_in_place(
                        Nonce::assume_unique_for_key([0; 12]),
                        Aad::from(*b"JB02"),
                        &mut record,
                    )
                    .unwrap();
                assert_eq!(clear, TEST_NAME.as_bytes());
                keys.push(key);
            }

            stream.write_u8(index).await.unwrap();
            if usize::from(index) >= keys.len() {
                // Keep the socket open: the client must reject before reading a reply length.
                assert_eq!(stream.read(&mut [0; 1]).await.unwrap(), 0);
                return;
            }
            let mut reply = br#"{"cert":[1,2,3],"start":42}"#.to_vec();
            keys[reply_key]
                .seal_in_place_append_tag(
                    Nonce::assume_unique_for_key([1; 12]),
                    Aad::from(*b"JB02"),
                    &mut reply,
                )
                .unwrap();
            stream
                .write_u16(reply.len().try_into().unwrap())
                .await
                .unwrap();
            stream.write_all(&reply).await.unwrap();
        };
        let (result, ()) =
            tokio::join!(join_with_start(&address, TEST_PASSWORD, TEST_NAME), server);
        result
    }

    #[tokio::test]
    async fn nas_jb02_uses_the_selected_nonzero_group() {
        let (endpoint, start) = multigroup_fixture(1, 1).await.unwrap();
        assert_eq!(endpoint.cert, [1, 2, 3]);
        assert_eq!(start, 42);
    }

    #[tokio::test]
    async fn nas_jb02_does_not_retry_with_another_group_key() {
        let result = multigroup_fixture(1, 0).await;
        assert!(matches!(result, Err(err) if err.code == "nas_handshake_failed"));
    }

    #[tokio::test]
    async fn nas_jb02_rejects_an_out_of_range_index_before_reading_reply() {
        let result = multigroup_fixture(3, 0).await;
        assert!(matches!(result, Err(err) if err.code == "nas_handshake_failed"));
    }

    #[tokio::test]
    async fn nas_jb02_rejects_invalid_group_counts_before_reading_messages() {
        for count in [0, 33] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let server = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut version = [0; 4];
                stream.read_exact(&mut version).await.unwrap();
                assert_eq!(&version, b"JB02");
                stream.write_all(&[9; 16]).await.unwrap();
                stream.write_u8(count).await.unwrap();
                assert_eq!(stream.read(&mut [0; 1]).await.unwrap(), 0);
            };
            let (result, ()) = tokio::join!(
                join_with_start::<u8>(&address, TEST_PASSWORD, TEST_NAME),
                server
            );
            assert!(matches!(result, Err(err) if err.code == "nas_handshake_failed"));
        }
    }

    #[cfg(unix)]
    fn write_test_identity(path: &std::path::Path, identity: &str) -> std::io::Result<()> {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};

        // Require a fresh path so a symlink or an existing file is never overwritten.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        writeln!(file, "{identity}")
    }

    // Use a disposable NAS: a successful poll registers a test device.
    // On Unix, JBOTS_TEST_ID_FILE may name a fresh temporary file for group comparison.
    #[tokio::test]
    #[ignore = "requires JBOTS_TEST_NAS_ADDRESS and JBOTS_TEST_NAS_PASSWORD"]
    async fn nas_join_poll_and_me_against_live_server() {
        let address = std::env::var("JBOTS_TEST_NAS_ADDRESS")
            .unwrap_or_else(|_| panic!("Set JBOTS_TEST_NAS_ADDRESS"));
        let password = std::env::var("JBOTS_TEST_NAS_PASSWORD")
            .unwrap_or_else(|_| panic!("Set JBOTS_TEST_NAS_PASSWORD"));
        // Decode only the poll fields, reusing the exact production exchange
        // without exposing AccessKeyAuthStart's private transaction secret.
        let (endpoint, poll): (_, DesktopAuthPollRequest) =
            join_with_start(&address, &password, "JBots bootstrap test")
                .await
                .unwrap_or_else(|_| panic!("NAS binding handshake failed"));
        let tls = endpoint
            .tls_config()
            .unwrap_or_else(|_| panic!("Invalid NAS TLS configuration"));
        let client = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(JOIN_TIMEOUT)
            .build()
            .unwrap_or_else(|_| panic!("Could not build NAS HTTPS client"));
        let response = client
            .post(format!("{}/account/auth/desktop/poll", endpoint.origin))
            .json(&poll)
            .send()
            .await
            .unwrap_or_else(|_| panic!("NAS poll request failed"));
        assert!(
            response.status().is_success(),
            "NAS poll returned a failure status"
        );
        let response: DesktopAuthPollResponse = response
            .json()
            .await
            .unwrap_or_else(|_| panic!("Invalid NAS poll response"));
        assert!(
            response.status == "authorized",
            "NAS poll did not authorize the device"
        );
        let tokens = response
            .tokens
            .unwrap_or_else(|| panic!("NAS poll did not issue tokens"));
        let response = client
            .get(format!("{}/account/me", endpoint.origin))
            .bearer_auth(&tokens.access_token)
            .send()
            .await
            .unwrap_or_else(|_| panic!("NAS me request failed"));
        assert!(
            response.status().is_success(),
            "NAS me returned a failure status"
        );
        let me: MarketMe = response
            .json()
            .await
            .unwrap_or_else(|_| panic!("Invalid NAS me response"));
        assert!(me.identity().is_some(), "NAS me did not return an identity");
        if let Some(path) = std::env::var_os("JBOTS_TEST_ID_FILE") {
            #[cfg(unix)]
            {
                let identity = me
                    .user
                    .identity_id()
                    .unwrap_or_else(|| panic!("NAS me did not return an identity ID"));
                write_test_identity(std::path::Path::new(&path), &identity)
                    .unwrap_or_else(|_| panic!("Could not write private test identity file"));
            }
            #[cfg(not(unix))]
            {
                let _ = path;
                panic!("JBOTS_TEST_ID_FILE requires Unix private file permissions");
            }
        }
    }
}
