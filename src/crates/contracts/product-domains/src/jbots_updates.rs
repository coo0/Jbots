//! Pure JBots preview update policy. The host supplies trusted keys, time,
//! device-local rollout seed and persisted checkpoints; this module performs no IO.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SAFE_INTEGER: u64 = (1 << 53) - 1;
const MAX_LIFETIME: u64 = 30 * 24 * 60 * 60;
const MAX_ENVELOPE: usize = 64 * 1024;
const MAX_PAYLOAD: usize = 48 * 1024;
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
const APK_BUILD_RANGE: std::ops::RangeInclusive<u64> = 16..=2_100_000_000;
const MAX_SIGNATURE: usize = 4096;
const TARGET_COUNT: usize = 7;
const DOWNLOAD_ROOT: &str = "https://github.com/coo0/Jbots/releases/download";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Envelope,
    UntrustedKey,
    Signature,
    Payload,
    Time,
    Replay,
    Asset,
    ChangedPackage(Target),
    InstalledIdentity,
    InstalledVersion,
    PackageInput,
    PackageSize,
    PackageDigest,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JBots update validation: {self:?}")
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    // These indices also define the persisted checkpoint package order.
    LinuxX64 = 0,
    WindowsX64Setup = 1,
    WindowsX64Portable = 2,
    MacosArm64 = 3,
    MacosX64 = 4,
    AndroidArm64 = 5,
    FnosX64 = 6,
}

impl Target {
    fn from_wire(platform: &str, kind: &str) -> Option<Self> {
        Some(match (platform, kind) {
            ("linux-x64", "appimage") => Self::LinuxX64,
            ("windows-x64", "exe") => Self::WindowsX64Setup,
            ("windows-x64", "zip") => Self::WindowsX64Portable,
            ("macos-arm64", "dmg") => Self::MacosArm64,
            ("macos-x64", "dmg") => Self::MacosX64,
            ("android", "apk") => Self::AndroidArm64,
            ("fnos", "fpk") => Self::FnosX64,
            _ => return None,
        })
    }

    pub fn identity(self) -> &'static str {
        match self {
            Self::AndroidArm64 => "com.jbots.mobile",
            Self::FnosX64 => "jbots-relay",
            _ => "com.jbots.desktop",
        }
    }

    fn signing(self) -> &'static str {
        match self {
            Self::AndroidArm64 => "jbots-debug-v2-v3",
            Self::FnosX64 => "unsigned",
            _ => "not-certified",
        }
    }

    fn name(self, version: &Version, build: u64) -> String {
        match self {
            Self::LinuxX64 => format!("JBots-{version}-x86_64.AppImage"),
            Self::WindowsX64Setup => format!("JBots-Desktop-{version}-windows-x64.exe"),
            Self::WindowsX64Portable => format!("JBots-Desktop-{version}-windows-x64-portable.zip"),
            Self::MacosArm64 => format!("JBots-Desktop-{version}-macos-arm64.dmg"),
            Self::MacosX64 => format!("JBots-Desktop-{version}-macos-x64.dmg"),
            Self::AndroidArm64 => format!("JBots-{version}-{build}-android-arm64-v8a-debug.apk"),
            Self::FnosX64 => format!("JBots-Server-{version}-x86_64-debug.fpk"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    key_id: String,
    payload_base64: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Payload {
    schema_version: u64,
    product: String,
    channel: String,
    sequence: u64,
    issued_at: u64,
    expires_at: u64,
    version: String,
    tag: String,
    notes: String,
    paused: bool,
    rollout: u8,
    assets: Vec<WireAsset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAsset {
    platform: String,
    name: String,
    version: String,
    signing: String,
    size: u64,
    sha256: String,
    kind: String,
    mode: Mode,
    identity: String,
    build: u64,
    signature: String,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Manual,
    Interactive,
    Paused,
}

/// Persist after accepting any catalog, even if paused or outside rollout. Store
/// per product/channel, not per key; the host owns atomic, non-rollback storage.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    sequence: u64,
    payload_sha256: [u8; 32],
    packages: [PackageRevision; TARGET_COUNT],
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PackageRevision {
    version: String,
    build: u64,
    sha256: [u8; 32],
}

pub struct Catalog {
    payload: Payload,
    version: Version,
    assets: Vec<Asset>,
    key: PublicKey,
    checkpoint: Checkpoint,
}

pub struct Asset {
    target: Target,
    name: String,
    version: Version,
    build: u64,
    mode: Mode,
    size: u64,
    sha256: [u8; 32],
    signature: Signature,
}

#[derive(Debug, Clone, Copy)]
pub enum InstalledVersion<'a> {
    Semver(&'a str),
    AndroidBuild(u64),
}

pub enum Decision<'a> {
    Current,
    Paused,
    OutsideRollout,
    Manual { asset: &'a Asset, url: String },
}

fn positive(value: u64) -> bool {
    (1..=SAFE_INTEGER).contains(&value)
}

fn version(value: &str) -> Option<Version> {
    let version = Version::parse(value).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn decode(value: &str, max: usize) -> Option<Vec<u8>> {
    if value.is_empty() || value.len() > max.div_ceil(3) * 4 {
        return None;
    }
    let bytes = STANDARD.decode(value).ok()?;
    (bytes.len() <= max).then_some(bytes)
}

fn signature(value: &str) -> Option<Signature> {
    let raw = decode(value, MAX_SIGNATURE)?;
    let text = std::str::from_utf8(&raw).ok()?;
    let mut lines = text.lines();
    let untrusted = lines.next()?;
    let file = lines.next()?;
    let trusted = lines.next()?;
    let global = lines.next()?;
    if lines.next().is_some()
        || !untrusted.starts_with("untrusted comment: ")
        || !trusted.starts_with("trusted comment: ")
        || [untrusted, file, trusted, global]
            .iter()
            .any(|line| line.bytes().any(|b| b.is_ascii_control() && b != b'\t'))
    {
        return None;
    }
    let file = decode(file, 74)?;
    if file.len() != 74 || !file.starts_with(b"ED") || decode(global, 64)?.len() != 64 {
        return None;
    }
    Signature::decode(text).ok()
}

fn trusted_key(key_id: &str, public_keys: &[&str]) -> Option<PublicKey> {
    public_keys.iter().find_map(|key| {
        let bytes = decode(key, 42)?;
        if bytes.len() != 42
            || !bytes.starts_with(b"Ed")
            || hex::encode(Sha256::digest(bytes)) != key_id
        {
            return None;
        }
        PublicKey::from_base64(key).ok()
    })
}

impl Payload {
    fn check_time(&self, now: u64) -> Result<(), Error> {
        if positive(self.issued_at)
            && positive(self.expires_at)
            && self.issued_at <= now
            && now < self.expires_at
            && self.expires_at - self.issued_at <= MAX_LIFETIME
        {
            Ok(())
        } else {
            Err(Error::Time)
        }
    }
}

impl WireAsset {
    fn validate(self, key: &PublicKey) -> Result<Asset, Error> {
        let target = Target::from_wire(&self.platform, &self.kind).ok_or(Error::Asset)?;
        let version = version(&self.version).ok_or(Error::Asset)?;
        let valid_build = if target == Target::AndroidArm64 {
            APK_BUILD_RANGE.contains(&self.build)
        } else {
            self.build == 0
        };
        if !valid_build
            || self.identity != target.identity()
            || self.signing != target.signing()
            || self.name != target.name(&version, self.build)
            || !(1..=MAX_PACKAGE).contains(&self.size)
            || !self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Asset);
        }
        let mut sha256 = [0; 32];
        hex::decode_to_slice(&self.sha256, &mut sha256).map_err(|_| Error::Asset)?;
        let signature = signature(&self.signature).ok_or(Error::Signature)?;
        // Check signature format and key binding now; verify package bytes later.
        key.verify_stream(&signature)
            .map_err(|_| Error::Signature)?;
        Ok(Asset {
            target,
            name: self.name,
            version,
            build: self.build,
            mode: self.mode,
            size: self.size,
            sha256,
            signature,
        })
    }
}

/// Returns the exact signed payload bytes. The caller must validate the payload
/// schema and its relationship to the authorized catalog offer before using it.
pub fn verify_envelope(bytes: &[u8], public_keys: &[&str]) -> Result<Vec<u8>, Error> {
    verify_signed_payload(bytes, public_keys).map(|(payload, _)| payload)
}

fn verify_signed_payload(
    bytes: &[u8],
    public_keys: &[&str],
) -> Result<(Vec<u8>, PublicKey), Error> {
    if bytes.len() > MAX_ENVELOPE {
        return Err(Error::Envelope);
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| Error::Envelope)?;
    let key = trusted_key(&envelope.key_id, public_keys).ok_or(Error::UntrustedKey)?;
    let signature = signature(&envelope.signature).ok_or(Error::Signature)?;
    let signed = decode(&envelope.payload_base64, MAX_PAYLOAD).ok_or(Error::Envelope)?;
    key.verify(&signed, &signature, false)
        .map_err(|_| Error::Signature)?;
    Ok((signed, key))
}

impl Catalog {
    /// `public_keys` must come from trusted product configuration, not the catalog.
    /// Use `None` for `previous` only if no checkpoint has ever been accepted.
    pub fn verify(
        bytes: &[u8],
        public_keys: &[&str],
        now: u64,
        previous: Option<&Checkpoint>,
    ) -> Result<Self, Error> {
        let (signed, key) = verify_signed_payload(bytes, public_keys)?;
        Self::from_verified_payload(&signed, key, now, previous)
    }

    fn from_verified_payload(
        signed: &[u8],
        key: PublicKey,
        now: u64,
        previous: Option<&Checkpoint>,
    ) -> Result<Self, Error> {
        let mut payload: Payload = serde_json::from_slice(signed).map_err(|_| Error::Payload)?;
        let version = version(&payload.version).ok_or(Error::Payload)?;
        if payload.schema_version != 1
            || payload.product != "jbots"
            || payload.channel != "preview"
            || !positive(payload.sequence)
            || payload.tag != format!("jbots-v{version}")
            || payload.notes.trim().is_empty()
            || payload.rollout > 100
        {
            return Err(Error::Payload);
        }
        payload.check_time(now)?;
        let payload_sha256: [u8; 32] = Sha256::digest(signed).into();
        if let Some(previous) = previous {
            if payload.sequence < previous.sequence
                || (payload.sequence == previous.sequence
                    && payload_sha256 != previous.payload_sha256)
            {
                return Err(Error::Replay);
            }
        }
        if payload.assets.len() != TARGET_COUNT {
            return Err(Error::Asset);
        }
        let mut assets = std::mem::take(&mut payload.assets)
            .into_iter()
            .map(|asset| asset.validate(&key))
            .collect::<Result<Vec<_>, _>>()?;
        assets.sort_unstable_by_key(|asset| asset.target as usize);
        for (index, asset) in assets.iter().enumerate() {
            if asset.target as usize != index
                || (asset.target.identity() == "com.jbots.desktop"
                    && asset.version != assets[0].version)
                || assets[..index]
                    .iter()
                    .any(|other| other.sha256 == asset.sha256)
            {
                return Err(Error::Asset);
            }
        }
        let packages = std::array::from_fn(|index| assets[index].revision());
        if let Some(previous) = previous {
            for (index, (current, prior)) in packages.iter().zip(&previous.packages).enumerate() {
                let same_revision = if current.build != 0 {
                    current.build == prior.build
                } else {
                    current.version == prior.version
                };
                if same_revision && current.sha256 != prior.sha256 {
                    return Err(Error::ChangedPackage(assets[index].target));
                }
            }
        }
        let checkpoint = Checkpoint {
            sequence: payload.sequence,
            payload_sha256,
            packages,
        };
        Ok(Self {
            payload,
            version,
            assets,
            key,
            checkpoint,
        })
    }

    pub fn checkpoint(&self) -> &Checkpoint {
        &self.checkpoint
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn notes(&self) -> &str {
        &self.payload.notes
    }

    pub fn assets(&self) -> &[Asset] {
        &self.assets
    }

    /// `target` and `identity` are facts of the locally installed application.
    /// Supply the same random device-local seed on each call; never transmit it.
    pub fn select(
        &self,
        target: Target,
        identity: &str,
        installed: InstalledVersion<'_>,
        device_seed: &[u8; 32],
        now: u64,
    ) -> Result<Decision<'_>, Error> {
        self.payload.check_time(now)?;
        let asset = &self.assets[target as usize];
        if target.identity() != identity {
            return Err(Error::InstalledIdentity);
        }
        let newer = match (target, installed) {
            (Target::AndroidArm64, InstalledVersion::AndroidBuild(build)) if positive(build) => {
                asset.build > build
            }
            (Target::AndroidArm64, _) => return Err(Error::InstalledVersion),
            (_, InstalledVersion::Semver(local)) => {
                asset.version > version(local).ok_or(Error::InstalledVersion)?
            }
            _ => return Err(Error::InstalledVersion),
        };
        if self.payload.paused || asset.mode == Mode::Paused {
            return Ok(Decision::Paused);
        }
        if !newer {
            return Ok(Decision::Current);
        }
        if asset.bucket(device_seed) >= u64::from(self.payload.rollout) {
            return Ok(Decision::OutsideRollout);
        }
        Ok(Decision::Manual {
            asset,
            url: format!("{DOWNLOAD_ROOT}/{}/{}", self.payload.tag, asset.name),
        })
    }

    /// Verifies only the package bytes, not platform signatures or permission
    /// to download/install. Chunks may be supplied by an external streaming host.
    pub fn verify_package<B: AsRef<[u8]>, E>(
        &self,
        target: Target,
        chunks: impl IntoIterator<Item = Result<B, E>>,
    ) -> Result<(), Error> {
        let asset = &self.assets[target as usize];
        let mut verifier = self
            .key
            .verify_stream(&asset.signature)
            .map_err(|_| Error::Signature)?;
        let mut sha256 = Sha256::new();
        let mut size = 0u64;
        for chunk in chunks {
            let chunk = chunk.map_err(|_| Error::PackageInput)?;
            let bytes = chunk.as_ref();
            size = size
                .checked_add(bytes.len() as u64)
                .filter(|n| *n <= asset.size)
                .ok_or(Error::PackageSize)?;
            sha256.update(bytes);
            verifier.update(bytes);
        }
        if size != asset.size {
            return Err(Error::PackageSize);
        }
        let digest: [u8; 32] = sha256.finalize().into();
        if digest != asset.sha256 {
            return Err(Error::PackageDigest);
        }
        verifier.finalize().map_err(|_| Error::Signature)
    }
}

impl Asset {
    pub fn target(&self) -> Target {
        self.target
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &Version {
        &self.version
    }

    pub fn build(&self) -> u64 {
        self.build
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn sha256(&self) -> String {
        hex::encode(self.sha256)
    }

    pub fn interactive(&self) -> bool {
        self.mode == Mode::Interactive
            && matches!(
                self.target,
                Target::LinuxX64
                    | Target::WindowsX64Setup
                    | Target::WindowsX64Portable
                    | Target::MacosArm64
                    | Target::MacosX64
                    | Target::AndroidArm64 // Preserve explicit opt-in in existing v1 catalogs.
            )
    }

    fn revision(&self) -> PackageRevision {
        PackageRevision {
            version: self.version.to_string(),
            build: self.build,
            sha256: self.sha256,
        }
    }

    fn bucket(&self, seed: &[u8; 32]) -> u64 {
        let mut hash = Sha256::new();
        hash.update(b"jbots-preview-rollout-v1\0");
        hash.update(seed);
        hash.update(self.target.identity().as_bytes());
        hash.update(b"\0");
        if self.target == Target::AndroidArm64 {
            hash.update(self.build.to_be_bytes());
        } else {
            hash.update(self.version.to_string().as_bytes());
        }
        let digest = hash.finalize();
        let mut prefix = [0; 8];
        prefix.copy_from_slice(&digest[..8]);
        u64::from_be_bytes(prefix) % 100
    }
}

#[cfg(test)]
mod tests;
