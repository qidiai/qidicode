//! B2: 供应链完整性校验（自更新二进制）。
//!
//! 下载的二进制在原子替换（[`crate::auto_update`] 的 `swap_managed_bin_links`）
//! 前，必须用 Ed25519 detached signature 校验通过才执行替换。受信公钥编译进
//! 二进制（`trusted_pubkey.bin`），对应私钥只存在于发布方的签名 secret 中，
//! 不进仓库。
//!
//! ## 受信公钥已启用（真实密钥）
//!
//! 仓库内 `trusted_pubkey.bin` 为真实 32 字节 Ed25519 公钥，与发布方签名
//! secret 中的私钥配对（私钥不在仓库内）。因此 [`verification_active`] 返回
//! true：自更新在原子替换前强制校验 `<binary>.sig`，校验失败则删除下载产物、
//! 保留旧版本、拒绝替换。发布每个 release 二进制时都必须同时上传匹配的
//! `.sig` sidecar，否则自更新会失败（这是预期行为，不是回归）。
//!
//! 若该文件被误还原成全零占位符，[`verification_active`] 返回 false，调用方
//! 会 fail-closed 拒绝自更新（见 `auto_update::download_verified_from_base`），
//! 而不是静默降级为"仅 HTTPS + smoke-test"。
//!
//! ## 测试 seam（仅 debug/test 构建）
//!
//! 集成测试需要用临时 keypair 给 mock 产物签名，但不能持有真实私钥。debug
//! 构建下，环境变量 `QIDI_UPDATE_TEST_PUBKEY_HEX`（64 位十六进制）可临时替换
//! 受信公钥，与 `tests/common` 里的固定 test seed 配对。该读取逻辑整段位于
//! `#[cfg(debug_assertions)]` 之下，**release 构建中不存在**，因此生产二进制
//! 不可能接受运行时公钥覆盖。

use ed25519_dalek::{Signature, SignatureError, Verifier, VerifyingKey};

/// 编译期嵌入的受信 Ed25519 公钥（原始 32 字节）。
///
/// 用 `include_bytes!` 从 crate 根的 `trusted_pubkey.bin` 加载——注意不是
/// `include!`（后者会把文件内容当 Rust 源码解析）。
///
/// 当前为真实发布公钥（与发布方签名 secret 中的私钥配对）。密钥轮换时替换
/// 该文件并重新编译。
pub const TRUSTED_PUBKEY: &[u8; 32] = include_bytes!("../trusted_pubkey.bin");

/// 全零占位符——文件若被还原成它，表示签名基础设施被拆除。
const PLACEHOLDER_PUBKEY: [u8; 32] = [0u8; 32];

/// 仅 debug/test 构建可用的测试公钥覆盖变量（64 位十六进制，32 字节 raw）。
///
/// release 构建不读取该变量（见 [`active_pubkey`] 的 `cfg` 分支）。
#[cfg(debug_assertions)]
pub const TEST_PUBKEY_ENV: &str = "QIDI_UPDATE_TEST_PUBKEY_HEX";

/// 当前生效的受信公钥。
///
/// release：恒为编译期 [`TRUSTED_PUBKEY`]，没有任何运行时覆盖入口。
/// debug/test：若 [`TEST_PUBKEY_ENV`] 为合法 64 位十六进制则临时使用它
/// （供集成测试用固定 test seed 签名 mock 产物），否则仍用 [`TRUSTED_PUBKEY`]。
#[cfg(not(debug_assertions))]
pub fn active_pubkey() -> [u8; 32] {
    *TRUSTED_PUBKEY
}

/// 当前生效的受信公钥（debug/test 版，见上）。
#[cfg(debug_assertions)]
pub fn active_pubkey() -> [u8; 32] {
    if let Ok(hex) = std::env::var(TEST_PUBKEY_ENV) {
        if let Some(key) = parse_pubkey_hex(&hex) {
            return key;
        }
        tracing::warn!("{TEST_PUBKEY_ENV} is not 64 hex chars; ignoring the test override");
    }
    *TRUSTED_PUBKEY
}

/// 是否已配置真实受信公钥（即签名校验是否生效）。
///
/// 编译期公钥为全零占位符时返回 false，调用方据此 fail-closed 拒绝自更新。
pub fn verification_active() -> bool {
    *TRUSTED_PUBKEY != PLACEHOLDER_PUBKEY
}

/// 用当前生效的受信公钥校验 `blob` 与其 detached 签名 `sig_bytes`。
///
/// 返回 `Ok(())` 表示完整性确认；`Err` 表示校验失败，调用方必须拒绝替换。
pub fn verify_download(blob: &[u8], sig_bytes: &[u8]) -> Result<(), SignatureError> {
    verify_with_key(&active_pubkey(), blob, sig_bytes)
}

/// 解析 64 位十六进制公钥（测试 seam 用）。非法输入返回 `None`。
///
/// release 构建不包含（无运行时公钥入口）；`cfg(test)` 时供单测使用。
#[cfg(any(test, debug_assertions))]
pub(crate) fn parse_pubkey_hex(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(key)
}

/// 纯校验核心：调用方显式提供公钥，便于单元测试用临时密钥对覆盖，而不依赖
/// 仓库里的受信公钥文件。
fn verify_with_key(pubkey: &[u8; 32], blob: &[u8], sig_bytes: &[u8]) -> Result<(), SignatureError> {
    let sig = Signature::from_slice(sig_bytes)?;
    let key = VerifyingKey::from_bytes(pubkey)?;
    key.verify(blob, &sig)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// 生成确定性的测试密钥对（不依赖随机源，测试可复现）。
    fn test_keypair() -> (SigningKey, [u8; 32]) {
        let mut seed = [0u8; 32];
        for (i, b) in seed.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(7).wrapping_add(1);
        }
        let sk = SigningKey::from_bytes(&seed);
        let pk = sk.verifying_key().to_bytes();
        (sk, pk)
    }

    #[test]
    fn valid_signature_passes() {
        let (sk, pk) = test_keypair();
        let msg = b"hello binary";
        let sig = sk.sign(msg);
        assert!(verify_with_key(&pk, msg, &sig.to_bytes()).is_ok());
    }

    #[test]
    fn tampered_blob_rejected() {
        let (sk, pk) = test_keypair();
        let msg = b"hello binary";
        let sig = sk.sign(msg);
        let mut tampered = msg.to_vec();
        tampered[0] ^= 0x01;
        assert!(verify_with_key(&pk, &tampered, &sig.to_bytes()).is_err());
    }

    #[test]
    fn tampered_signature_rejected() {
        let (sk, pk) = test_keypair();
        let msg = b"hello binary";
        let mut sig_bytes = sk.sign(msg).to_bytes();
        sig_bytes[0] ^= 0x01;
        assert!(verify_with_key(&pk, msg, &sig_bytes).is_err());
    }

    #[test]
    fn wrong_key_rejected() {
        let (sk, _pk) = test_keypair();
        let msg = b"hello binary";
        let sig = sk.sign(msg);
        let other_pk = SigningKey::from_bytes(&[9u8; 32])
            .verifying_key()
            .to_bytes();
        assert!(verify_with_key(&other_pk, msg, &sig.to_bytes()).is_err());
    }

    #[test]
    fn malformed_signature_length_rejected() {
        let (_sk, pk) = test_keypair();
        // 长度不对的签名必须被拒绝而非 panic。
        assert!(verify_with_key(&pk, b"msg", &[0u8; 10]).is_err());
    }

    #[test]
    fn verification_active_with_real_pubkey() {
        // 仓库内为真实发布公钥，签名校验必须生效。
        assert!(verification_active());
        assert_ne!(*TRUSTED_PUBKEY, PLACEHOLDER_PUBKEY);
        // 钉死具体字节：防止占位符或错文件被悄悄塞回。
        let expected = hex32("e56ba2972d99914e44590f7f131ef64203926cdaf16e1dec1b061adb99fe8799");
        assert_eq!(*TRUSTED_PUBKEY, expected);
    }

    #[test]
    fn real_pubkey_rejects_signature_from_other_key() {
        // 真实公钥只认配对私钥：用测试 keypair 签的产物必须被拒绝。
        let (sk, _pk) = test_keypair();
        let msg = b"hello binary";
        let sig = sk.sign(msg);
        assert!(verify_with_key(TRUSTED_PUBKEY, msg, &sig.to_bytes()).is_err());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn parse_pubkey_hex_roundtrip_and_rejects_bad_input() {
        let key = test_keypair().1;
        let hex = key.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(parse_pubkey_hex(&hex), Some(key));
        // 大写也接受。
        assert_eq!(parse_pubkey_hex(&hex.to_uppercase()), Some(key));
        // 长度不对 / 非十六进制 → None（覆盖被忽略，而不是 panic）。
        assert_eq!(parse_pubkey_hex(""), None);
        assert_eq!(parse_pubkey_hex(&hex[..62]), None);
        assert_eq!(parse_pubkey_hex(&format!("{hex}00")), None);
        assert_eq!(parse_pubkey_hex(&"zz".repeat(32)), None);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[serial_test::serial]
    fn test_pubkey_env_override_is_honored_in_debug_builds() {
        // SAFETY: `serial` 保证同一时刻没有其它测试线程读该变量。
        unsafe { std::env::remove_var(TEST_PUBKEY_ENV) };
        assert_eq!(active_pubkey(), *TRUSTED_PUBKEY, "no env → compiled-in key");

        let (sk, pk) = test_keypair();
        let hex = pk.iter().map(|b| format!("{b:02x}")).collect::<String>();
        unsafe { std::env::set_var(TEST_PUBKEY_ENV, &hex) };
        assert_eq!(active_pubkey(), pk, "env override applies in debug builds");

        // 端到端：verify_download 走 active_pubkey，因此测试签名可通过。
        let msg = b"mock binary";
        let sig = sk.sign(msg);
        assert!(verify_download(msg, &sig.to_bytes()).is_ok());
        // 而真实私钥签的（这里用别的 key 模拟）必须被拒绝。
        let other = SigningKey::from_bytes(&[9u8; 32]);
        assert!(verify_download(msg, &other.sign(msg).to_bytes()).is_err());

        // 非法值被忽略，回落编译期公钥。
        unsafe { std::env::set_var(TEST_PUBKEY_ENV, "not-hex") };
        assert_eq!(active_pubkey(), *TRUSTED_PUBKEY);

        unsafe { std::env::remove_var(TEST_PUBKEY_ENV) };
    }

    /// 测试 helper：十六进制 → 32 字节公钥。无条件编入 `cfg(test)`，因为
    /// `verification_active_with_real_pubkey` 在 release test 构建里也会调用它。
    fn hex32(s: &str) -> [u8; 32] {
        parse_pubkey_hex(s).expect("valid test hex")
    }
}

/// 对集成测试暴露与 `verify_download` 同一版本的 ed25519-dalek。
///
/// 让 `tests/common` 用固定 test seed 生成 keypair、对 mock 产物签名时，签名
/// 类型与生产校验端**逐字节相同**（不会因 workspace 里出现另一版 dalek 而
/// 出现"类型不匹配 / 格式漂移"的假通过）。
pub use ed25519_dalek;
