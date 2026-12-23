//! Compatibility adapters for upstream Fernet tokens.
use ::fernet::Fernet;
use base64::{Engine, engine::general_purpose::URL_SAFE};
use sha2::{Digest, Sha256};

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}
pub fn hex_encode_lower(bytes: &[u8]) -> String {
    hex::encode(bytes)
}
pub fn hex_decode(input: &str) -> Result<Vec<u8>, ()> {
    hex::decode(input).map_err(|_| ())
}
fn base64url_decode_strict(input: &[u8]) -> Result<Vec<u8>, ()> {
    URL_SAFE.decode(input).map_err(|_| ())
}
pub fn decode_fernet_key(encoded: &[u8]) -> Result<[u8; 32], ()> {
    base64url_decode_strict(encoded)?.try_into().map_err(|_| ())
}
pub fn unseal(key: &[u8; 32], encoded: &[u8]) -> Result<Vec<u8>, ()> {
    let token = std::str::from_utf8(encoded).map_err(|_| ())?;
    Fernet::new(&URL_SAFE.encode(key))
        .ok_or(())?
        .decrypt(token)
        .map_err(|_| ())
}
#[cfg(test)]
pub fn base64url_encode(input: &[u8]) -> Vec<u8> {
    URL_SAFE.encode(input).into_bytes()
}
#[cfg(test)]
pub fn seal(key: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    Fernet::new(&URL_SAFE.encode(key))
        .unwrap()
        .encrypt(plaintext)
        .into_bytes()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            hex_encode_lower(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_encode_lower(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn fernet_unseal_matches_python_v2_vector() {
        let key =
            decode_fernet_key(b"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").expect("decode key");
        let token = b"gAAAAABq2kNkgjWhgcqNaqgTDmLLJcUhwlcqlQWrJdo-eU6wfVxRtSpIZ639ASTjquwmChBNTh-wZjhrQEJsCbj7WAWa9du2HvGZOS9xUs-aUHbvNEjdHX9oB19AP-xGCawbhzptj_yhVFsWHPy3WYgDT70lDW9FsP2rcdwP_qVi7FuCdyXPgE8_zMsD_RuF-mZ3oL22lUL4rcjOmrghMdHCfSGB26F6yA==";
        let plain = unseal(&key, token).expect("unseal vector");
        let decoded: serde_json::Value = serde_json::from_slice(&plain).expect("valid json");
        assert_eq!(
            decoded,
            serde_json::json!({
                "kind": "meta",
                "id": "signing-key",
                "value": {
                    "key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8="
                }
            })
        );
    }

    #[test]
    fn fernet_seal_round_trip_and_tamper_rejection() {
        let key = [0x11u8; 32];
        let token = seal(&key, b"private");
        assert_eq!(unseal(&key, &token).unwrap(), b"private");

        let mut bad = token.clone();
        let mid = bad.len() / 2;
        bad[mid] ^= 1;
        assert!(unseal(&key, &bad).is_err());

        let mut wrong_key = key;
        wrong_key[0] ^= 1;
        assert!(unseal(&wrong_key, &token).is_err());

        assert!(base64url_decode_strict(b"AAEC").is_ok());
        // Non-zero trailing pad bit must be rejected under strict decoding.
        assert!(base64url_decode_strict(b"AB==").is_err());
        assert!(base64url_decode_strict(b"AAEC\n").is_err());
    }
}
