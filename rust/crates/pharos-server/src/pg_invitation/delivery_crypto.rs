//! Private authenticated encryption for short-lived invitation delivery.
//! A Host-owned registered key reference must resolve before this capability opens.
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use rand::{RngCore, rngs::OsRng};
use zeroize::Zeroizing;

pub(super) struct DeliveryKey {
    id: String,
    secret: Zeroizing<[u8; 32]>,
}
#[derive(Clone, Copy)]
pub(super) struct Context<'a> {
    pub tenant: &'a str,
    pub principal: &'a str,
    pub membership: &'a str,
    pub request_key: &'a str,
    pub fingerprint: &'a [u8],
    pub invitation_id: &'a str,
    pub framework_id: &'a str,
    pub expires: i64,
}
pub(super) struct Envelope {
    pub key_id: String,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    Invalid,
    Unavailable,
}
fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}
fn aad(key_id: &str, c: &Context<'_>) -> Result<Vec<u8>, Error> {
    if ![
        key_id,
        c.tenant,
        c.principal,
        c.membership,
        c.request_key,
        c.invitation_id,
        c.framework_id,
    ]
    .iter()
    .all(|s| valid(s))
        || c.fingerprint.len() != 32
        || c.expires <= 0
    {
        return Err(Error::Invalid);
    }
    let mut out = b"pharos-invitation-delivery-v1\0".to_vec();
    for part in [
        key_id.as_bytes(),
        c.tenant.as_bytes(),
        c.principal.as_bytes(),
        c.membership.as_bytes(),
        c.request_key.as_bytes(),
        c.fingerprint,
        c.invitation_id.as_bytes(),
        c.framework_id.as_bytes(),
        &c.expires.to_be_bytes(),
    ] {
        out.extend_from_slice(&(part.len() as u64).to_be_bytes());
        out.extend_from_slice(part)
    }
    Ok(out)
}
impl DeliveryKey {
    /// Only trusted Host configuration may call this; no source or logs contain key bytes.
    pub(super) fn from_host(key_ref: &str, secret: Zeroizing<[u8; 32]>) -> Result<Self, Error> {
        if !valid(key_ref) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            id: key_ref.into(),
            secret,
        })
    }
    pub(super) fn seal(&self, c: &Context<'_>, token: &str) -> Result<Envelope, Error> {
        if token.len() != 69
            || !token.starts_with("phi1_")
            || !token[5..]
                .bytes()
                .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
        {
            return Err(Error::Invalid);
        }
        let cipher =
            Aes256Gcm::new_from_slice(self.secret.as_ref()).map_err(|_| Error::Unavailable)?;
        let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: token.as_bytes(),
                    aad: &aad(&self.id, c)?,
                },
            )
            .map_err(|_| Error::Unavailable)?;
        Ok(Envelope {
            key_id: self.id.clone(),
            nonce,
            ciphertext,
        })
    }
    pub(super) fn open(&self, c: &Context<'_>, e: &Envelope) -> Result<Zeroizing<String>, Error> {
        if e.key_id != self.id {
            return Err(Error::Unavailable);
        }
        let cipher =
            Aes256Gcm::new_from_slice(self.secret.as_ref()).map_err(|_| Error::Unavailable)?;
        let value = cipher
            .decrypt(
                Nonce::from_slice(&e.nonce),
                Payload {
                    msg: &e.ciphertext,
                    aad: &aad(&self.id, c)?,
                },
            )
            .map_err(|_| Error::Unavailable)?;
        let bytes = Zeroizing::new(value);
        let token = std::str::from_utf8(&bytes).map_err(|_| Error::Unavailable)?;
        if token.len() != 69
            || !token.starts_with("phi1_")
            || !token[5..]
                .bytes()
                .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
        {
            return Err(Error::Unavailable);
        }
        Ok(Zeroizing::new(token.to_owned()))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ciphertext_is_bound_to_exact_scope_and_expiry() {
        let key = DeliveryKey::from_host("test-key", Zeroizing::new([19; 32])).unwrap();
        let fp = [1; 32];
        let c = Context {
            tenant: "a",
            principal: "p",
            membership: "m",
            request_key: "k",
            fingerprint: &fp,
            invitation_id: "i",
            framework_id: "f",
            expires: 42,
        };
        let token = format!("phi1_{}", "a".repeat(64));
        let e = key.seal(&c, &token).unwrap();
        assert_ne!(e.ciphertext, token.as_bytes());
        assert_eq!(key.open(&c, &e).unwrap().as_str(), token);
        for changed in [
            Context { tenant: "b", ..c },
            Context {
                principal: "other",
                ..c
            },
            Context {
                membership: "rejoined",
                ..c
            },
            Context {
                request_key: "other-key",
                ..c
            },
            Context {
                invitation_id: "other-invitation",
                ..c
            },
            Context {
                framework_id: "other-framework",
                ..c
            },
        ] {
            assert!(key.open(&changed, &e).is_err());
        }
        let changed = Context { expires: 43, ..c };
        assert!(key.open(&changed, &e).is_err());
        let mut tampered = e.ciphertext.clone();
        tampered[0] ^= 1;
        assert!(
            key.open(
                &c,
                &Envelope {
                    key_id: e.key_id.clone(),
                    nonce: e.nonce,
                    ciphertext: tampered
                }
            )
            .is_err()
        );
    }
}

/// An immutable Host-installed snapshot; write with the active version and
/// read by persisted version. Retain old versions until all deliveries expire.
pub(super) struct DeliveryKeyRing {
    active: String,
    keys: std::collections::HashMap<String, DeliveryKey>,
}
impl DeliveryKeyRing {
    pub(super) fn from_host(active: &str, keys: Vec<DeliveryKey>) -> Result<Self, Error> {
        let mut map = std::collections::HashMap::new();
        for key in keys {
            if map.insert(key.id.clone(), key).is_some() {
                return Err(Error::Invalid);
            }
        }
        if !map.contains_key(active) {
            return Err(Error::Unavailable);
        }
        Ok(Self {
            active: active.to_owned(),
            keys: map,
        })
    }
    pub(super) fn seal(&self, c: &Context<'_>, token: &str) -> Result<Envelope, Error> {
        self.keys
            .get(&self.active)
            .ok_or(Error::Unavailable)?
            .seal(c, token)
    }
    pub(super) fn open(&self, c: &Context<'_>, e: &Envelope) -> Result<Zeroizing<String>, Error> {
        self.keys
            .get(&e.key_id)
            .ok_or(Error::Unavailable)?
            .open(c, e)
    }
}
#[cfg(test)]
mod rotation_tests {
    use super::*;
    #[test]
    fn new_version_writes_old_version_remains_readable() {
        let fp = [7; 32];
        let c = Context {
            tenant: "tenant",
            principal: "principal",
            membership: "old-member",
            request_key: "key",
            fingerprint: &fp,
            invitation_id: "id",
            framework_id: "framework",
            expires: 42,
        };
        let token = format!("phi1_{}", "b".repeat(64));
        let old = DeliveryKey::from_host("v1", Zeroizing::new([1; 32]))
            .unwrap()
            .seal(&c, &token)
            .unwrap();
        let rotated = DeliveryKeyRing::from_host(
            "v2",
            vec![
                DeliveryKey::from_host("v1", Zeroizing::new([1; 32])).unwrap(),
                DeliveryKey::from_host("v2", Zeroizing::new([2; 32])).unwrap(),
            ],
        )
        .unwrap();
        assert_eq!(rotated.open(&c, &old).unwrap().as_str(), token);
        let next = rotated.seal(&c, &token).unwrap();
        assert_eq!(next.key_id, "v2");
        assert_ne!(old.nonce, next.nonce);
        let after_rejoin = Context {
            membership: "new-member",
            ..c
        };
        assert!(rotated.open(&after_rejoin, &old).is_err());
        let retired = DeliveryKeyRing::from_host(
            "v2",
            vec![DeliveryKey::from_host("v2", Zeroizing::new([2; 32])).unwrap()],
        )
        .unwrap();
        assert!(retired.open(&c, &old).is_err());
    }
}
