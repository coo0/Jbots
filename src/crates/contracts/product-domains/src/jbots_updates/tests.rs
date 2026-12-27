use super::*;
use serde_json::{json, Value};

// Public b"test" fixture from the minisign-verify crate documentation.
const KEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
const SIG: &str = "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1633700835\tfile:test\tprehashed
wLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";
const ISSUED: u64 = 1_800_000_000;

fn digest_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn envelope(payload: &[u8]) -> Value {
    json!({
        "keyId": digest_bytes(&STANDARD.decode(KEY).unwrap()),
        "payloadBase64": STANDARD.encode(payload),
        "signature": STANDARD.encode(SIG),
    })
}

fn payload() -> Value {
    let specs = [
        ("linux-x64", "appimage", "JBots-2.0.0-x86_64.AppImage"),
        ("windows-x64", "exe", "JBots-Desktop-2.0.0-windows-x64.exe"),
        (
            "windows-x64",
            "zip",
            "JBots-Desktop-2.0.0-windows-x64-portable.zip",
        ),
        ("macos-arm64", "dmg", "JBots-Desktop-2.0.0-macos-arm64.dmg"),
        ("macos-x64", "dmg", "JBots-Desktop-2.0.0-macos-x64.dmg"),
        (
            "android",
            "apk",
            "JBots-2.0.0-17-android-arm64-v8a-debug.apk",
        ),
        ("fnos", "fpk", "JBots-Server-2.0.16-x86_64-debug.fpk"),
    ];
    let assets: Vec<_> = specs.into_iter().enumerate().map(|(i, (platform, kind, name))| {
        let target = Target::from_wire(platform, kind).unwrap();
        json!({
            "platform": platform, "kind": kind, "name": name, "identity": target.identity(),
            "version": if platform == "fnos" { "2.0.16" } else { "2.0.0" },
            "build": if platform == "android" { 17 } else { 0 },
            "signing": target.signing(), "mode": "manual", "size": 4,
            "sha256": if i == 0 { digest_bytes(b"test") } else { digest_bytes(name.as_bytes()) },
            "signature": STANDARD.encode(SIG),
        })
    }).collect();
    json!({
        "schemaVersion": 1, "product": "jbots", "channel": "preview", "sequence": 3,
        "issuedAt": ISSUED, "expiresAt": ISSUED + MAX_LIFETIME,
        "version": "2.0.16", "tag": "jbots-v2.0.16", "notes": "Preview",
        "paused": false, "rollout": 100, "assets": assets,
    })
}

fn check(payload: &Value, now: u64, previous: Option<&Checkpoint>) -> Result<Catalog, Error> {
    Catalog::from_verified_payload(
        &serde_json::to_vec(payload).unwrap(),
        PublicKey::from_base64(KEY).unwrap(),
        now,
        previous,
    )
}

#[test]
fn verifies_signature_before_payload_parsing() {
    let verify = |value: Value, keys: &[&str]| {
        Catalog::verify(&serde_json::to_vec(&value).unwrap(), keys, ISSUED, None)
    };
    assert!(matches!(
        verify(envelope(b"Test"), &[KEY]),
        Err(Error::Signature)
    ));
    assert!(matches!(
        verify(envelope(b"test"), &[KEY]),
        Err(Error::Payload)
    ));
    assert!(matches!(
        verify(envelope(b"test"), &[]),
        Err(Error::UntrustedKey)
    ));
    let raw = format!(
        r#"{{"keyId":"duplicate",{}"#,
        &envelope(b"test").to_string()[1..]
    );
    assert!(matches!(
        Catalog::verify(raw.as_bytes(), &[KEY], ISSUED, None),
        Err(Error::Envelope)
    ));
}

#[test]
fn verifies_opaque_envelope_without_parsing_or_reserializing_payload() {
    let verify =
        |value: Value, keys: &[&str]| verify_envelope(&serde_json::to_vec(&value).unwrap(), keys);
    assert_eq!(
        verify(envelope(b"test"), &[KEY]).unwrap().as_slice(),
        b"test"
    );
    assert_eq!(verify(envelope(b"Test"), &[KEY]), Err(Error::Signature));
    assert_eq!(verify(envelope(b"test"), &[]), Err(Error::UntrustedKey));
    let mut extra = envelope(b"test");
    extra["unexpected"] = json!(true);
    assert_eq!(verify(extra, &[KEY]), Err(Error::Envelope));
}

#[test]
fn rejects_bad_schema_time_and_package_matrix() {
    let valid = payload();
    for (key, value) in [
        ("product", json!("openbitfun")),
        ("channel", json!("stable")),
        ("rollout", json!(101)),
        ("sequence", json!(SAFE_INTEGER + 1)),
    ] {
        let mut item = valid.clone();
        item[key] = value;
        assert!(matches!(check(&item, ISSUED, None), Err(Error::Payload)));
    }
    assert!(matches!(check(&valid, ISSUED - 1, None), Err(Error::Time)));
    assert!(matches!(
        check(&valid, ISSUED + MAX_LIFETIME, None),
        Err(Error::Time)
    ));
    let mut invalid = valid.clone();
    invalid["expiresAt"] = json!(ISSUED + MAX_LIFETIME + 1);
    assert!(matches!(check(&invalid, ISSUED, None), Err(Error::Time)));
    invalid = valid.clone();
    invalid["assets"][0]["mode"] = json!("automatic");
    assert!(matches!(check(&invalid, ISSUED, None), Err(Error::Payload)));
    invalid = valid.clone();
    invalid["assets"][0]["url"] = json!("https://example.invalid/pkg");
    assert!(matches!(check(&invalid, ISSUED, None), Err(Error::Payload)));
    invalid["assets"][0] = valid["assets"][1].clone();
    assert!(matches!(check(&invalid, ISSUED, None), Err(Error::Asset)));
    let raw = valid
        .to_string()
        .replacen("\"name\":", "\"name\":\"duplicate\",\"name\":", 1);
    let parsed = Catalog::from_verified_payload(
        raw.as_bytes(),
        PublicKey::from_base64(KEY).unwrap(),
        ISSUED,
        None,
    );
    assert!(matches!(parsed, Err(Error::Payload)));
}

#[test]
fn enforces_node_size_and_build_limits() {
    let mut bytes = envelope(b"test").to_string().into_bytes();
    bytes.resize(64 * 1024, b' ');
    assert!(matches!(
        Catalog::verify(&bytes, &[KEY], ISSUED, None),
        Err(Error::Payload)
    ));
    bytes.push(b' ');
    assert!(matches!(
        Catalog::verify(&bytes, &[KEY], ISSUED, None),
        Err(Error::Envelope)
    ));
    assert!(decode(&STANDARD.encode(vec![0; 48 * 1024]), MAX_PAYLOAD).is_some());
    assert!(decode(&STANDARD.encode(vec![0; 48 * 1024 + 1]), MAX_PAYLOAD).is_none());

    let mut record = payload();
    record["assets"][0]["size"] = json!(512 * 1024 * 1024);
    assert!(check(&record, ISSUED, None).is_ok());
    record["assets"][0]["size"] = json!(512 * 1024 * 1024 + 1);
    assert!(matches!(check(&record, ISSUED, None), Err(Error::Asset)));

    let mut record = payload();
    for (build, valid) in [
        (15, false),
        (16, true),
        (2_100_000_000, true),
        (2_100_000_001, false),
    ] {
        record["assets"][5]["build"] = json!(build);
        record["assets"][5]["name"] =
            json!(format!("JBots-2.0.0-{build}-android-arm64-v8a-debug.apk"));
        assert_eq!(check(&record, ISSUED, None).is_ok(), valid, "build {build}");
    }
}

#[test]
fn prevents_replay_and_selects_by_local_component() {
    let mut record = payload();
    let first = check(&record, ISSUED, None).unwrap();
    let previous = first.checkpoint();
    assert!(check(&record, ISSUED, Some(previous)).is_ok());
    record["sequence"] = json!(2);
    assert!(matches!(
        check(&record, ISSUED, Some(previous)),
        Err(Error::Replay)
    ));
    record["sequence"] = json!(3);
    record["rollout"] = json!(0);
    assert!(matches!(
        check(&record, ISSUED, Some(previous)),
        Err(Error::Replay)
    ));
    record["sequence"] = json!(4);
    let withheld = check(&record, ISSUED, Some(previous)).unwrap();
    let android = |catalog: &Catalog, build| {
        catalog
            .select(
                Target::AndroidArm64,
                "com.jbots.mobile",
                InstalledVersion::AndroidBuild(build),
                &[0; 32],
                ISSUED,
            )
            .map(|decision| match decision {
                Decision::Manual { url, .. } => url,
                Decision::Current => "current".into(),
                Decision::OutsideRollout => "withheld".into(),
                Decision::Paused => "paused".into(),
            })
            .unwrap()
    };
    assert_eq!(android(&withheld, 16), "withheld");
    assert_eq!(android(&first, 17), "current");
    assert_eq!(android(&first, 18), "current");
    assert_eq!(
        android(&first, 16),
        format!("{DOWNLOAD_ROOT}/jbots-v2.0.16/JBots-2.0.0-17-android-arm64-v8a-debug.apk")
    );
    assert!(matches!(
        first.select(
            Target::WindowsX64Portable,
            "com.jbots.desktop",
            InstalledVersion::Semver("2.0.0"),
            &[0; 32],
            ISSUED
        ),
        Ok(Decision::Current)
    ));
    record["paused"] = json!(true);
    assert_eq!(
        android(&check(&record, ISSUED, Some(previous)).unwrap(), 16),
        "paused"
    );
    record["assets"][0]["sha256"] = json!(digest_bytes(b"Test"));
    assert!(matches!(
        check(&record, ISSUED, Some(previous)),
        Err(Error::ChangedPackage(Target::LinuxX64))
    ));
}

#[test]
fn retired_mixed_preview_checkpoint_survives_unified_version_numbering() {
    let historical = include_bytes!("../../../../../../scripts/jbots/release/preview-2.0.17.json");
    let key = include_str!("../../../../../../products/jbots/preview.pub").trim();
    let accepted = Catalog::verify(historical, &[key], 1_798_212_226, None).unwrap();
    assert_eq!(accepted.version().to_string(), "2.0.17");
    assert_eq!(accepted.checkpoint().sequence, 51_806_294_568);
    assert!(accepted
        .assets()
        .iter()
        .all(|asset| asset.mode == Mode::Manual));
    assert_eq!(accepted.assets()[Target::AndroidArm64 as usize].build(), 17);
    assert_eq!(
        accepted.assets()[Target::FnosX64 as usize]
            .version()
            .to_string(),
        "2.0.17"
    );
    let persisted = serde_json::to_vec(accepted.checkpoint()).unwrap();
    let previous: Checkpoint = serde_json::from_slice(&persisted).unwrap();
    let mut next = payload();
    let mut set_version = |release: &str, desktop: &str, build: u64| {
        next["sequence"] = json!(previous.sequence + 1);
        next["version"] = json!(release);
        next["tag"] = json!(format!("jbots-v{release}"));
        for asset in next["assets"].as_array_mut().unwrap() {
            let revision = if asset["platform"] == "fnos" {
                release
            } else {
                desktop
            };
            let target = Target::from_wire(
                asset["platform"].as_str().unwrap(),
                asset["kind"].as_str().unwrap(),
            )
            .unwrap();
            let build = if target == Target::AndroidArm64 {
                build
            } else {
                0
            };
            asset["version"] = json!(revision);
            asset["build"] = json!(build);
            asset["name"] = json!(target.name(&version(revision).unwrap(), build));
            if target.identity() == "com.jbots.desktop" {
                asset["mode"] = json!("interactive");
            }
        }
        check(&next, ISSUED, Some(&previous))
    };
    assert!(matches!(
        set_version("2.0.1", "2.0.1", 17),
        Err(Error::ChangedPackage(Target::LinuxX64))
    ));
    assert!(matches!(
        set_version("2.0.2", "2.0.2", 17),
        Err(Error::ChangedPackage(Target::AndroidArm64))
    ));
    let successor = set_version("2.0.2", "2.0.2", 18).unwrap();
    assert_eq!(
        successor
            .assets()
            .iter()
            .filter(|asset| asset.interactive())
            .map(Asset::target)
            .collect::<Vec<_>>(),
        [
            Target::LinuxX64,
            Target::WindowsX64Setup,
            Target::WindowsX64Portable,
            Target::MacosArm64,
            Target::MacosX64,
        ]
    );
    for (target, installed) in [
        (Target::LinuxX64, InstalledVersion::Semver("2.0.1")),
        (Target::AndroidArm64, InstalledVersion::AndroidBuild(17)),
    ] {
        assert!(
            matches!(successor.select(target, target.identity(), installed, &[0; 32], ISSUED),
            Ok(Decision::Manual { asset, .. }) if asset.version().to_string() == "2.0.2")
        );
    }
    assert!(matches!(
        successor.select(
            Target::FnosX64,
            Target::FnosX64.identity(),
            InstalledVersion::Semver("2.0.17"),
            &[0; 32],
            ISSUED
        ),
        Ok(Decision::Current)
    ));
    next["sequence"] = json!(previous.sequence);
    assert!(matches!(
        check(&next, ISSUED, Some(&previous)),
        Err(Error::Replay)
    ));
}

#[test]
fn verifies_stream_size_digest_and_signature() {
    let mut record = payload();
    let catalog = check(&record, ISSUED, None).unwrap();
    let verify = |catalog: &Catalog, parts: &[&[u8]]| {
        catalog.verify_package(
            Target::LinuxX64,
            parts.iter().copied().map(Ok::<_, std::convert::Infallible>),
        )
    };
    assert_eq!(verify(&catalog, &[b"t", b"est"]), Ok(()));
    assert_eq!(verify(&catalog, &[b"tes"]), Err(Error::PackageSize));
    assert_eq!(verify(&catalog, &[b"test!"]), Err(Error::PackageSize));
    assert_eq!(verify(&catalog, &[b"Test"]), Err(Error::PackageDigest));
    record["assets"][0]["sha256"] = json!(digest_bytes(b"Test"));
    let wrong_signature = check(&record, ISSUED, None).unwrap();
    assert_eq!(verify(&wrong_signature, &[b"Test"]), Err(Error::Signature));
}

#[test]
#[ignore = "requires JBOTS_TEST_CATALOG, JBOTS_TEST_PUBKEY and JBOTS_TEST_PACKAGES"]
fn node_catalog_fixture() {
    use std::{
        env, fs,
        io::Read,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    let dir = PathBuf::from(env::var_os("JBOTS_TEST_PACKAGES").expect("seven-package directory"));
    let bytes = fs::read(env::var_os("JBOTS_TEST_CATALOG").expect("catalog file path")).unwrap();
    let key = env::var("JBOTS_TEST_PUBKEY").expect("Minisign public key in Base64");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let catalog = Catalog::verify(&bytes, &[&key], now, None).unwrap();
    assert_eq!(catalog.assets().len(), TARGET_COUNT);
    for asset in catalog.assets() {
        let mut file = fs::File::open(dir.join(asset.name()))
            .unwrap_or_else(|e| panic!("{}: {e}", asset.name()));
        let chunks = std::iter::from_fn(|| {
            let mut buf = vec![0; 64 * 1024];
            match file.read(&mut buf) {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some(Ok(buf))
                }
                Err(err) => Some(Err(err)),
            }
        });
        catalog
            .verify_package(asset.target(), chunks)
            .unwrap_or_else(|e| panic!("{}: {e}", asset.name()));
    }
}
