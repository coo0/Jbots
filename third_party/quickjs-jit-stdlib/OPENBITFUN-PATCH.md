# QuickJS JIT standard library for NSH desktop

NSH 0.11.1 requires exactly
[quickjs-jit-stdlib 0.15.3](https://crates.io/crates/quickjs-jit-stdlib/0.15.3).
Its crypto feature requests the removed `rsa/sha2` feature, preventing an
upgrade past the affected prerelease in
[RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html).
The override belongs to the desktop runner workspace so locked Cargo builds
and packaged apps use the same dependency graph.

The source is the published archive (SHA-256
`194636e38eda3b4142c65a263b6f4a3f513decf8badd7a583e95df812dca5055`,
commit `fcb78cb24ec33fc4dc33aaab45edaed7a8874b5f`). The original license,
notice and LLRT import record remain here. The standalone lockfile, original
pre-publication manifest and Cargo VCS metadata are omitted.

The two changes follow [upstream PR 46](https://github.com/quickjs-jit/quickjs-jit/pull/46)
for the older 0.14.2 release.

- The published `Cargo.toml` uses RSA 0.10.0 with its built-in SHA-2 support,
  opts into PKCS#1 v1.5 signatures for Web Crypto compatibility and enables
  `getrandom` for the library's default blinding. The copy is unpublished,
  isolated from the root workspace, and lists only the Tokio test features it uses.
- `src/llrt/llrt_crypto/provider/rust/mod.rs` imports the stable key names
  under the existing local names.

Verify with `cargo test --manifest-path third_party/quickjs-jit-stdlib/Cargo.toml --lib test_rsa_`
and `cargo test --locked --manifest-path src/apps/desktop-nsh/native/Cargo.toml --features runner --bin openbitfun-nsh desktop_engine_hashes_whiteboard_revisions`.

When NSH selects a release compatible with stable RSA, remove this copy, the
desktop Cargo patch and its entry in `VENDORED_EXTERNAL_PACKAGES`. Refresh the
desktop lockfile and recheck the runner's crypto feature.
