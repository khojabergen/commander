//! Field encryption for `*_enc` columns with a data key kept in the OS keychain.

use crate::db::{self, Connection};
use crate::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

const NONCE_LEN: usize = 24;

/// Holds the 32-byte data key and encrypts or decrypts single fields.
pub struct Vault {
    key: Zeroizing<[u8; 32]>,
}

impl Vault {
    /// Vault with an explicit key.
    pub fn new(key: [u8; 32]) -> Self {
        Self {
            key: Zeroizing::new(key),
        }
    }

    /// Loads the data key from the OS keychain, creating and storing one on first run. Fails with
    /// [`Error::KeyMissing`] instead of creating a new key while `conn` holds encrypted values.
    pub fn from_keychain(conn: &Connection) -> Result<Self> {
        Self::from_entry(&keyring::Entry::new("commander", "vault-data-key")?, conn)
    }

    /// [`Vault::from_keychain`] with the keychain entry given.
    pub fn from_entry(entry: &keyring::Entry, conn: &Connection) -> Result<Self> {
        let mut key = Zeroizing::new([0u8; 32]);
        match entry.get_password() {
            Ok(encoded) => {
                let encoded = Zeroizing::new(encoded);
                let bytes = Zeroizing::new(
                    STANDARD
                        .decode(encoded.as_bytes())
                        .map_err(|_| Error::Crypto)?,
                );
                if bytes.len() != key.len() {
                    return Err(Error::Crypto);
                }
                key.copy_from_slice(&bytes);
            }
            Err(keyring::Error::NoEntry) if db::has_secrets(conn)? => {
                return Err(Error::KeyMissing);
            }
            Err(keyring::Error::NoEntry) => {
                *key = <[u8; 32]>::generate();
                entry.set_password(&Zeroizing::new(STANDARD.encode(key.as_slice())))?;
            }
            Err(e) => return Err(e.into()),
        }
        Ok(Self { key })
    }

    /// Encrypts `plaintext` bound to `table`.`column` of row `id`; returns nonce || ciphertext.
    pub fn encrypt(
        &self,
        table: &str,
        column: &str,
        id: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>> {
        let nonce = XNonce::generate();
        let aad = aad(table, column, id);
        let ciphertext = self
            .cipher()
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| Error::Crypto)?;
        Ok([nonce.as_slice(), &ciphertext].concat())
    }

    /// Decrypts a blob made by [`Vault::encrypt`] for the same table, column and row id.
    pub fn decrypt(
        &self,
        table: &str,
        column: &str,
        id: &str,
        blob: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        let (nonce, ciphertext) = blob.split_at_checked(NONCE_LEN).ok_or(Error::Crypto)?;
        let nonce = XNonce::try_from(nonce).map_err(|_| Error::Crypto)?;
        let aad = aad(table, column, id);
        self.cipher()
            .decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| Error::Crypto)
    }

    /// [`Vault::decrypt`] for UTF-8 text such as passwords and private keys.
    pub fn decrypt_string(
        &self,
        table: &str,
        column: &str,
        id: &str,
        blob: &[u8],
    ) -> Result<Zeroizing<String>> {
        let mut bytes = self.decrypt(table, column, id, blob)?;
        String::from_utf8(std::mem::take(&mut *bytes))
            .map(Zeroizing::new)
            .map_err(|_| Error::Crypto)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.key).into())
    }
}

fn aad(table: &str, column: &str, id: &str) -> String {
    format!("{table}:{column}:{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let vault = Vault::new([7; 32]);
        let blob = vault
            .encrypt("hosts", "password_enc", "h1", b"s3cret")
            .unwrap();
        assert_eq!(blob.len(), NONCE_LEN + 6 + 16);
        assert_ne!(&blob[NONCE_LEN..NONCE_LEN + 6], b"s3cret");
        let plain = vault
            .decrypt_string("hosts", "password_enc", "h1", &blob)
            .unwrap();
        assert_eq!(plain.as_str(), "s3cret");
    }

    #[test]
    fn tampering_fails() {
        let vault = Vault::new([7; 32]);
        let blob = vault
            .encrypt("hosts", "password_enc", "h1", b"s3cret")
            .unwrap();
        assert!(vault.decrypt("hosts", "password_enc", "h2", &blob).is_err());
        assert!(vault.decrypt("keys", "password_enc", "h1", &blob).is_err());
        assert!(
            vault
                .decrypt("hosts", "passphrase_enc", "h1", &blob)
                .is_err()
        );
        assert!(
            Vault::new([8; 32])
                .decrypt("hosts", "password_enc", "h1", &blob)
                .is_err()
        );
        let mut flipped = blob.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert!(
            vault
                .decrypt("hosts", "password_enc", "h1", &flipped)
                .is_err()
        );
        assert!(
            vault
                .decrypt("hosts", "password_enc", "h1", &blob[..10])
                .is_err()
        );
    }

    #[test]
    fn missing_key_is_not_replaced_until_secrets_are_cleared() {
        use crate::db::hosts;
        let dir = tempfile::tempdir().unwrap();
        let conn = db::open(&dir.path().join("t.db")).unwrap();
        let input = crate::model::HostInput {
            group_id: None,
            name: "web".into(),
            address: "10.0.0.5".into(),
            port: 22,
            username: "root".into(),
            auth_kind: crate::model::AuthKind::Password,
            key_id: None,
            color: None,
            jump_host_id: None,
        };
        let host = hosts::create(&conn, &input).unwrap();
        hosts::set_password(&conn, &Vault::new([9; 32]), &host.id, "hunter2").unwrap();
        let entry =
            keyring::Entry::new_with_credential(Box::new(keyring::mock::MockCredential::default()));

        assert!(matches!(
            Vault::from_entry(&entry, &conn),
            Err(Error::KeyMissing)
        ));
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));

        db::clear_secrets(&conn).unwrap();
        let password: Option<Vec<u8>> = conn
            .query_row(
                "SELECT password_enc FROM hosts WHERE id = ?1",
                [&host.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(password, None);
        let vault = Vault::from_entry(&entry, &conn).unwrap();
        hosts::set_password(&conn, &vault, &host.id, "fresh").unwrap();
        let reloaded = Vault::from_entry(&entry, &conn).unwrap();
        let stored = hosts::password(&conn, &reloaded, &host.id).unwrap();
        assert_eq!(stored.as_deref().map(String::as_str), Some("fresh"));
    }
}
