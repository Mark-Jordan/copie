//! Pairing codes, device tokens, and their persisted shape.
//!
//! A phone never sends a password. It exchanges a short, single-use pairing
//! code for a long-lived device token, and only a SHA-256 of that token is
//! written to configuration. Revoking a device is therefore deleting one row.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PAIR_CODE_LEN: usize = 6;
/// Long enough to scan a QR code, short enough that a leaked screenshot dies.
pub const PAIR_CODE_TTL: Duration = Duration::from_secs(300);
pub const DEVICE_NAME_MAX: usize = 40;

// No 0/O or 1/I: a code is often typed by hand when the camera cannot focus.
const PAIR_CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// One paired phone or tablet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Hex SHA-256 of the bearer token. The token itself is never stored.
    pub token_hash: String,
    pub created_ms: u64,
    pub last_seen_ms: u64,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

fn random_bytes(len: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// A fresh bearer token. 256 bits, URL-safe so it survives headers and logs.
pub fn new_token() -> std::io::Result<String> {
    use base64::Engine as _;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes(32)?))
}

pub fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Compare without an early exit, so timing cannot leak a matching prefix.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

/// Build a device row and the token the phone must send from now on.
pub fn new_device(name: &str) -> std::io::Result<(Device, String)> {
    let token = new_token()?;
    let id = hex(&random_bytes(8)?);
    let now = now_ms();
    Ok((
        Device {
            id,
            name: device_name(name),
            token_hash: token_hash(&token),
            created_ms: now,
            last_seen_ms: now,
        },
        token,
    ))
}

/// Trim, drop control characters, and cap the length of a browser-supplied
/// name before it is written to configuration or rendered anywhere.
pub fn device_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|ch| !ch.is_control())
        .take(DEVICE_NAME_MAX)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Phone".to_string()
    } else {
        cleaned.to_string()
    }
}

/// Index of the device owning `token`, if any.
pub fn verify_token(devices: &[Device], token: &str) -> Option<usize> {
    if token.is_empty() || devices.is_empty() {
        return None;
    }
    let hash = token_hash(token);
    devices
        .iter()
        .position(|device| constant_time_eq(device.token_hash.as_bytes(), hash.as_bytes()))
}

/// The short code shown next to the QR code.
#[derive(Clone, Debug)]
pub struct PairCode {
    code: String,
    expires: Instant,
}

impl PairCode {
    pub fn generate() -> Self {
        // The OS generator can fail on a starved system. A time-seeded code is
        // still single-use and expires in five minutes, so pairing keeps
        // working instead of the gateway refusing to start.
        let code = random_bytes(PAIR_CODE_LEN)
            .map(|bytes| {
                bytes
                    .iter()
                    .map(|byte| {
                        char::from(PAIR_CODE_ALPHABET
                            [usize::from(*byte) % PAIR_CODE_ALPHABET.len()])
                    })
                    .collect::<String>()
            })
            .unwrap_or_else(|_| {
                let seed = now_ms();
                (0..PAIR_CODE_LEN)
                    .map(|index| {
                        let shift = (index * 5) % 32;
                        let value =
                            ((seed >> shift) as usize + index * 7) % PAIR_CODE_ALPHABET.len();
                        char::from(PAIR_CODE_ALPHABET[value])
                    })
                    .collect()
            });
        Self {
            code,
            expires: Instant::now() + PAIR_CODE_TTL,
        }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn is_valid(&self) -> bool {
        Instant::now() < self.expires
    }

    /// Whole seconds left, for the settings row and the phone's countdown.
    pub fn ttl_secs(&self) -> u64 {
        let deadline = self.expires;
        let now = Instant::now();
        if now >= deadline {
            return 0;
        }
        u64::try_from((deadline - now).as_secs()).unwrap_or(0)
    }

    /// Codes are typed by hand, so accept lowercase and stray spaces or dashes.
    pub fn matches(&self, candidate: &str) -> bool {
        if !self.is_valid() {
            return false;
        }
        let normalized: String = candidate
            .chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '-')
            .flat_map(char::to_uppercase)
            .collect();
        constant_time_eq(normalized.as_bytes(), self.code.as_bytes())
    }
}

impl Default for PairCode {
    fn default() -> Self {
        Self::generate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_codes_use_the_unambiguous_alphabet_and_expire() {
        let code = PairCode::generate();
        assert_eq!(code.code().len(), PAIR_CODE_LEN);
        assert!(
            code.code()
                .bytes()
                .all(|byte| PAIR_CODE_ALPHABET.contains(&byte))
        );
        assert!(!code.code().contains('0'));
        assert!(code.is_valid());
        assert!(code.ttl_secs() <= PAIR_CODE_TTL.as_secs());
    }

    #[test]
    fn matching_codes_ignore_case_spacing_and_dashes() {
        let code = PairCode::generate();
        let typed = code.code().to_lowercase();
        let spaced = format!(" {} {}", &typed[..2], &typed[2..]);
        assert!(code.matches(&typed));
        assert!(code.matches(&spaced));
        assert!(!code.matches("ZZZZZZ"));
        assert!(!code.matches(""));
    }

    #[test]
    fn expired_codes_never_match() {
        let mut code = PairCode::generate();
        code.expires = Instant::now() - Duration::from_secs(1);
        let current = code.code().to_string();
        assert!(!code.is_valid());
        assert_eq!(code.ttl_secs(), 0);
        assert!(!code.matches(&current));
    }

    #[test]
    fn tokens_are_high_entropy_and_only_the_hash_is_stored() {
        let (device, token) = new_device("  Ada's iPhone\n ").unwrap();
        assert_eq!(device.name, "Ada's iPhone");
        assert!(token.len() >= 40);
        assert_eq!(device.token_hash, token_hash(&token));
        assert!(!device.token_hash.contains(&token));
        let (other, _) = new_device("Phone").unwrap();
        assert_ne!(device.id, other.id);
        assert_ne!(device.token_hash, other.token_hash);
    }

    #[test]
    fn verification_finds_the_owner_and_refuses_everything_else() {
        let (phone, token) = new_device("Phone").unwrap();
        let (tablet, tablet_token) = new_device("Tablet").unwrap();
        let devices = vec![phone, tablet];
        assert_eq!(verify_token(&devices, &token), Some(0));
        assert_eq!(verify_token(&devices, &tablet_token), Some(1));
        assert_eq!(verify_token(&devices, "nope"), None);
        assert_eq!(verify_token(&devices, ""), None);
        assert_eq!(verify_token(&[], &token), None);
    }

    #[test]
    fn constant_time_comparison_still_compares_content() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
