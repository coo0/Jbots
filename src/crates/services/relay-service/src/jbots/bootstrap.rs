//! First contact only. No bearer credentials or passwords on the raw TCP stream.
//! Each fresh SPAKE2 exchange protects exactly one record in each direction.
use super::store;
use anyhow::{ensure, Context};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

// A TCP tunnel may collapse all devices to one source address. Limit the whole
// installation, including aborted exchanges, before doing any password work.
fn admit() -> anyhow::Result<()> {
    static ATTEMPTS: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
    let mut attempts = ATTEMPTS.lock().map_err(|_| anyhow::anyhow!("Busy"))?;
    attempts.retain(|t| t.elapsed() < Duration::from_secs(60));
    ensure!(attempts.len() < 10, "Too many binding attempts");
    attempts.push(Instant::now());
    Ok(())
}

/// The listener sets a deadline over the whole exchange and bounds concurrency.
pub async fn bootstrap(
    mut stream: TcpStream,
    cert: Vec<u8>,
    identity_db: PathBuf,
) -> anyhow::Result<()> {
    let mut version = [0; 4];
    stream.read_exact(&mut version).await?;
    let multi = &version == b"JB02";
    ensure!(multi || &version == b"JB01", "Unsupported binding version");
    admit()?;
    let db = store::open_pool(&identity_db).await?;
    let bindings = store::binding_materials(&db).await?;
    let count = bindings.len();
    ensure!(
        (1..=32).contains(&count) && (multi || count == 1),
        "Binding unavailable"
    );
    let salt = &bindings[0].1;
    ensure!(
        salt.len() == 16 && bindings.iter().all(|b| &b.1 == salt),
        "Invalid binding configuration"
    );
    let mut challenge = salt.clone();
    if multi {
        challenge.push(count as u8);
    }
    // Independent exchanges share only the public salt, not a password identifier.
    let mut exchanges = Vec::with_capacity(count);
    for (_, _, material) in &bindings {
        let (exchange, message) = Spake2::<Ed25519Group>::start_b(
            &Password::new(material),
            &Identity::new(b"JBots-device-v1"),
            &Identity::new(b"JBots-relay-v1"),
        );
        exchanges.push(exchange);
        challenge.extend_from_slice(&message);
    }
    stream.write_all(&challenge).await?;
    let mut matched = None;
    for (index, exchange) in exchanges.into_iter().enumerate() {
        let mut peer = [0; 33];
        stream.read_exact(&mut peer).await?;
        let key = exchange
            .finish(&peer)
            .map_err(|_| anyhow::anyhow!("Invalid binding message"))?;
        let key = LessSafeKey::new(
            UnboundKey::new(&CHACHA20_POLY1305, &key)
                .map_err(|_| anyhow::anyhow!("Invalid session key"))?,
        );
        let n = stream.read_u16().await? as usize;
        ensure!((17..=336).contains(&n), "Invalid device name record");
        let mut record = vec![0; n];
        stream.read_exact(&mut record).await?;
        if let Ok(clear) = key.open_in_place(
            Nonce::assume_unique_for_key([0; 12]),
            Aad::from(version),
            &mut record,
        ) {
            ensure!(matched.is_none(), "Ambiguous binding");
            let name =
                store::display_name(std::str::from_utf8(clear)?).context("Invalid device name")?;
            matched = Some((index, key, name.to_owned()));
        }
    }
    let (index, key, name) = matched.context("Binding failed")?;
    let (group, _, material) = &bindings[index];
    let store::AccessKeyStart::Started((id, secret, expires)) =
        store::start_bound(&db, group, material, &name).await?
    else {
        anyhow::bail!("Binding unavailable")
    };
    let mut reply = serde_json::to_vec(&serde_json::json!({"cert":cert,"start":{
        "transactionId":id,"transactionSecret":secret,"expiresAt":expires,"pollIntervalSeconds":1
    }}))?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key([1; 12]),
        Aad::from(version),
        &mut reply,
    )
    .map_err(|_| anyhow::anyhow!("Binding response failed"))?;
    if multi {
        stream.write_u8(index as u8).await?;
    }
    stream.write_u16(reply.len().try_into()?).await?;
    stream.write_all(&reply).await?;
    Ok(())
}
