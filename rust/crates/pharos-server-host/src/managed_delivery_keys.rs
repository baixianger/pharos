//! Trusted Host-only adapter. References come from operator configuration,
//! never from an HTTP request. Registry injection supplies the environment.
use pharos_server::ManagedDeliveryKeyResolver;
use std::collections::HashMap;
use zeroize::Zeroizing;

pub struct ManagedEnvironmentKeys {
    names: HashMap<String, String>,
}
impl ManagedEnvironmentKeys {
    pub fn from_operator_config(names: HashMap<String, String>) -> Result<Self, ()> {
        if names.is_empty()
            || names.len() > 16
            || names.iter().any(|(reference, name)| {
                reference.is_empty()
                    || reference.len() > 512
                    || reference.chars().any(char::is_control)
                    || name.is_empty()
                    || name.len() > 128
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            })
        {
            return Err(());
        }
        Ok(Self { names })
    }
}
impl ManagedDeliveryKeyResolver for ManagedEnvironmentKeys {
    fn resolve(&self, reference: &str) -> Result<Zeroizing<[u8; 32]>, ()> {
        let name = self.names.get(reference).ok_or(())?;
        let encoded = Zeroizing::new(std::env::var(name).map_err(|_| ())?);
        let bytes = encoded.as_bytes();
        if bytes.len() != 64 {
            return Err(());
        }
        let nibble = |b: u8| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err(()),
        };
        let mut key = Zeroizing::new([0u8; 32]);
        for (i, pair) in bytes.chunks_exact(2).enumerate() {
            key[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Ok(key)
    }
}
