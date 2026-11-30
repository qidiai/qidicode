# SamplerConfig Debug redaction validation

- `cargo test -p cf-sampler`: 209 passed / 0 failed.
- `cargo test -p cf-sampler config::tests`: 4 passed / 0 failed.
- `cargo check --workspace --tests`: 0 errors.
- `rustfmt --edition 2024 --check crates/codegen/cf-sampler/src/config.rs`: passed.
- Regression tests cover primary api_key, extra_headers, and fallback_configs.
