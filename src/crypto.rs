use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::interpreter::RuntimeError;
use crate::json;
use crate::value::Value;

// --- Pure-Rust FIPS 180-4 SHA-256 ---

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for block in padded.as_chunks::<64>().0 {
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word =
                u32::from_be_bytes([block[off], block[off + 1], block[off + 2], block[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    to_hex(&sha256_bytes(data))
}

// --- RFC 2104 HMAC-SHA256 ---

pub fn hmac_sha256_bytes(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256_bytes(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&ipad);
    inner.extend_from_slice(msg);
    let inner_hash = sha256_bytes(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&opad);
    outer.extend_from_slice(&inner_hash);
    sha256_bytes(&outer)
}

pub fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    to_hex(&hmac_sha256_bytes(key, msg))
}

// --- PBKDF2-HMAC-SHA256 (1-block 32-byte DK) ---

fn pbkdf2_hmac_sha256_32(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());

    let mut u = hmac_sha256_bytes(password, &salt_block);
    let mut dk = u;
    for _ in 1..iterations {
        u = hmac_sha256_bytes(password, &u);
        for i in 0..32 {
            dk[i] ^= u[i];
        }
    }
    dk
}

const DEFAULT_PBKDF2_ITERS: u32 = 10_000;
const MIN_PBKDF2_ITERS: u32 = 10_000;
const MAX_PBKDF2_ITERS: u32 = 1_000_000;
const MIN_SALT_BYTES: usize = 16;

pub fn hash_password(password: &str) -> String {
    let salt = random_bytes(MIN_SALT_BYTES);
    let dk = pbkdf2_hmac_sha256_32(password.as_bytes(), &salt, DEFAULT_PBKDF2_ITERS);
    format!(
        "lkh${}${}${}",
        DEFAULT_PBKDF2_ITERS,
        to_hex(&salt),
        to_hex(&dk)
    )
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "lkh" {
        return false;
    }
    let Ok(iters) = parts[1].parse::<u32>() else {
        return false;
    };
    if !(MIN_PBKDF2_ITERS..=MAX_PBKDF2_ITERS).contains(&iters) {
        return false;
    }
    let (Some(salt), Some(expected)) = (from_hex(parts[2]), from_hex(parts[3])) else {
        return false;
    };
    if salt.len() < MIN_SALT_BYTES || expected.len() != 32 {
        return false;
    }
    let actual = pbkdf2_hmac_sha256_32(password.as_bytes(), &salt, iters);
    constant_time_eq(&actual, &expected)
}

// --- HS256 JWT (RFC 7519) ---

pub fn jwt_sign(
    payload: &Value,
    secret: &str,
    ttl_seconds: Option<u64>,
    line: usize,
    column: usize,
) -> Result<String, RuntimeError> {
    if secret.is_empty() {
        return Err(RuntimeError {
            message: "crypto.jwt_sign() requires a non-empty secret.".to_string(),
            line,
            column,
        });
    }
    let mut claims = match payload {
        Value::Dict(d) => d.borrow().clone(),
        other => {
            return Err(RuntimeError {
                message: format!(
                    "crypto.jwt_sign() expects a Dict payload, found {}.",
                    other.type_name()
                ),
                line,
                column,
            })
        }
    };

    let now = unix_timestamp_secs();
    if !claims.iter().any(|(k, _)| k == "iat") {
        claims.push(("iat".to_string(), Value::Number(now as f64)));
    }
    if let Some(ttl) = ttl_seconds {
        let exp = now.saturating_add(ttl);
        if let Some((_, existing)) = claims.iter_mut().find(|(k, _)| k == "exp") {
            *existing = Value::Number(exp as f64);
        } else {
            claims.push(("exp".to_string(), Value::Number(exp as f64)));
        }
    }

    let header_json = r#"{"alg":"HS256","typ":"JWT"}"#;
    let payload_val = Value::new_dict(claims);
    let payload_json = json::stringify(&payload_val).map_err(|msg| RuntimeError {
        message: format!("crypto.jwt_sign() failed to encode payload: {}", msg),
        line,
        column,
    })?;

    let header_b64 = base64url_encode(header_json.as_bytes());
    let payload_b64 = base64url_encode(payload_json.as_bytes());
    let signing_input = format!("{}.{}", header_b64, payload_b64);
    let sig = hmac_sha256_bytes(secret.as_bytes(), signing_input.as_bytes());
    let sig_b64 = base64url_encode(&sig);

    Ok(format!("{}.{}", signing_input, sig_b64))
}

pub fn jwt_verify(
    token: &str,
    secret: &str,
    line: usize,
    column: usize,
) -> Result<Value, RuntimeError> {
    let err = |msg: &str| RuntimeError {
        message: format!("Invalid JWT: {}", msg),
        line,
        column,
    };

    if secret.is_empty() {
        return Err(err("secret must not be empty."));
    }

    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(err("expected 3 dot-separated segments."));
    }

    let header_bytes =
        base64url_decode(parts[0]).ok_or_else(|| err("invalid header base64url."))?;
    let header_str =
        std::str::from_utf8(&header_bytes).map_err(|_| err("header is not valid UTF-8."))?;
    let header_val = json::parse(header_str).map_err(|_| err("header is not valid JSON."))?;
    let is_hs256 = match &header_val {
        Value::Dict(d) => {
            let borrowed = d.borrow();
            let alg_entries: Vec<&Value> = borrowed
                .iter()
                .filter(|(k, _)| k == "alg")
                .map(|(_, v)| v)
                .collect();
            alg_entries.len() == 1 && *alg_entries[0] == Value::String("HS256".to_string())
        }
        _ => false,
    };
    if !is_hs256 {
        return Err(err("unsupported algorithm (only HS256 is supported)."));
    }

    let signing_input = format!("{}.{}", parts[0], parts[1]);
    let expected_sig = hmac_sha256_bytes(secret.as_bytes(), signing_input.as_bytes());
    let provided_sig =
        base64url_decode(parts[2]).ok_or_else(|| err("invalid signature base64url."))?;
    if !constant_time_eq(&expected_sig, &provided_sig) {
        return Err(err("signature verification failed."));
    }

    let payload_bytes =
        base64url_decode(parts[1]).ok_or_else(|| err("invalid payload base64url."))?;
    let payload_str =
        std::str::from_utf8(&payload_bytes).map_err(|_| err("payload is not valid UTF-8."))?;
    let payload_val = json::parse(payload_str).map_err(|_| err("payload is not valid JSON."))?;

    let Value::Dict(d) = &payload_val else {
        return Err(err("payload must be a JSON object."));
    };
    {
        let now = unix_timestamp_secs() as f64;
        let borrowed = d.borrow();
        if let Some((_, exp_val)) = borrowed.iter().find(|(k, _)| k == "exp") {
            match exp_val {
                Value::Number(exp) if exp.is_finite() => {
                    if now >= *exp {
                        return Err(err("token has expired."));
                    }
                }
                _ => return Err(err("'exp' claim must be a finite numeric timestamp.")),
            }
        }
        if let Some((_, nbf_val)) = borrowed.iter().find(|(k, _)| k == "nbf") {
            match nbf_val {
                Value::Number(nbf) if nbf.is_finite() => {
                    if now < *nbf {
                        return Err(err("token is not yet valid (nbf)."));
                    }
                }
                _ => return Err(err("'nbf' claim must be a finite numeric timestamp.")),
            }
        }
    }

    Ok(payload_val)
}

// --- Helpers: Random, Hex, Base64URL, Constant-time comparison ---

static RNG_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let pid = std::process::id();
    while out.len() < len {
        // Combine 4 independent OS-seeded RandomState instances (256 bits of per-block
        // entropy) with monotonic counter, timestamp, and PID, then whiten with SHA-256.
        let mut seed_buf = Vec::with_capacity(60);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for lane in 0u64..4 {
            let state = RandomState::new();
            let mut h = state.build_hasher();
            let ctr = RNG_COUNTER.fetch_add(1, Ordering::Relaxed);
            h.write_u128(nanos);
            h.write_u64(ctr);
            h.write_u64(lane);
            h.write_u32(pid);
            seed_buf.extend_from_slice(&h.finish().to_le_bytes());
        }
        seed_buf.extend_from_slice(&nanos.to_le_bytes());
        seed_buf.extend_from_slice(&pid.to_le_bytes());
        let block = sha256_bytes(&seed_buf);
        let take = (len - out.len()).min(block.len());
        out.extend_from_slice(&block[..take]);
    }
    out
}

pub fn random_hex(num_bytes: usize) -> String {
    to_hex(&random_bytes(num_bytes))
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for i in (0..bytes.len()).step_by(2) {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const B64URL_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(B64URL_TABLE[((n >> 18) & 63) as usize] as char);
        out.push(B64URL_TABLE[((n >> 12) & 63) as usize] as char);
        out.push(B64URL_TABLE[((n >> 6) & 63) as usize] as char);
        out.push(B64URL_TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(B64URL_TABLE[((n >> 18) & 63) as usize] as char);
        out.push(B64URL_TABLE[((n >> 12) & 63) as usize] as char);
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(B64URL_TABLE[((n >> 18) & 63) as usize] as char);
        out.push(B64URL_TABLE[((n >> 12) & 63) as usize] as char);
        out.push(B64URL_TABLE[((n >> 6) & 63) as usize] as char);
    }
    out
}

pub fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.trim_end_matches('=').as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_standard_sha256_and_hmac_vectors() {
        // Official NIST FIPS 180-4 SHA-256("abc")
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Official RFC 4231 Test Case 2: HMAC-SHA256("Jefe", "what do ya want for nothing?")
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn hashes_verifies_passwords_and_round_trips_jwt() {
        let hash = hash_password("super_secret_123");
        assert!(hash.starts_with("lkh$10000$"));
        assert!(verify_password("super_secret_123", &hash));
        assert!(!verify_password("wrong_password", &hash));

        let claims = Value::new_dict(vec![
            ("sub".to_string(), Value::String("user_1".to_string())),
            ("role".to_string(), Value::String("admin".to_string())),
        ]);
        let token = jwt_sign(&claims, "my-secret", Some(3600), 1, 1).expect("jwt_sign failed");
        let verified = jwt_verify(&token, "my-secret", 1, 1).expect("jwt_verify failed");
        if let Value::Dict(d) = verified {
            assert!(d
                .borrow()
                .iter()
                .any(|(k, v)| k == "sub" && *v == Value::String("user_1".to_string())));
        } else {
            panic!("expected dict from jwt_verify");
        }

        // Wrong secret must fail
        assert!(jwt_verify(&token, "wrong-secret", 1, 1).is_err());

        // Expired token must fail
        let expired = jwt_sign(
            &Value::new_dict(vec![("exp".to_string(), Value::Number(1.0))]),
            "my-secret",
            None,
            1,
            1,
        )
        .unwrap();
        let err = jwt_verify(&expired, "my-secret", 1, 1).unwrap_err();
        assert!(err.message.contains("expired"));
    }
}
