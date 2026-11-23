//! Keys repo. Private keys and passphrases are stored encrypted; only public data is returned.

use super::new_id;
use crate::model::{KeyKind, SshKey};
use crate::{Error, Result, Vault};
use rusqlite::{Connection, OptionalExtension, params};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, HashAlg, PrivateKey, decode_secret_key};
use zeroize::Zeroizing;

/// All keys ordered by name.
pub fn list(conn: &Connection) -> Result<Vec<SshKey>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, public_key, fingerprint, passphrase_enc IS NOT NULL
         FROM keys ORDER BY name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SshKey {
            id: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            public_key: r.get(3)?,
            fingerprint: r.get(4)?,
            has_passphrase: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A validated key with its secrets encrypted, ready for [`insert`].
pub struct Parsed {
    key: SshKey,
    private_key_enc: Vec<u8>,
    passphrase_enc: Option<Vec<u8>>,
}

impl Parsed {
    /// SHA256 fingerprint of the key.
    pub fn fingerprint(&self) -> &str {
        &self.key.fingerprint
    }
}

/// Validates an OpenSSH, PEM or PuTTY private key and encrypts its original text.
/// The passphrase is dropped for plain keys. An encrypted OpenSSH key without one is kept
/// locked, and its passphrase is asked when connecting.
/// Touches no database, so the slow passphrase check runs without holding the connection.
pub fn parse(
    vault: &Vault,
    name: &str,
    private_key: &str,
    passphrase: Option<&str>,
) -> Result<Parsed> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Invalid("key name is required"));
    }
    let invalid = |e: russh::keys::Error| Error::Key(e.to_string());
    let passphrase = passphrase.filter(|p| !p.is_empty());
    let (key, passphrase) = match decode_secret_key(private_key, None) {
        Ok(key) => (key, None),
        Err(_) if passphrase.is_some() => (
            decode_secret_key(private_key, passphrase).map_err(invalid)?,
            passphrase,
        ),
        Err(e) => match PrivateKey::from_openssh(private_key) {
            Ok(locked) if locked.is_encrypted() => (locked, None),
            _ => return Err(invalid(e)),
        },
    };
    let kind = match key.algorithm() {
        Algorithm::Ed25519 => KeyKind::Ed25519,
        Algorithm::Rsa { .. } => KeyKind::Rsa,
        Algorithm::Ecdsa { .. } => KeyKind::Ecdsa,
        other => return Err(Error::Key(format!("unsupported key type {other}"))),
    };
    let ssh_key = SshKey {
        id: new_id(),
        name: name.into(),
        kind,
        public_key: key
            .public_key()
            .to_openssh()
            .map_err(|e| Error::Key(e.to_string()))?,
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        has_passphrase: passphrase.is_some(),
    };
    let id = ssh_key.id.as_str();
    let private_key_enc = vault.encrypt("keys", "private_key_enc", id, private_key.as_bytes())?;
    let passphrase_enc = passphrase
        .map(|p| vault.encrypt("keys", "passphrase_enc", id, p.as_bytes()))
        .transpose()?;
    Ok(Parsed {
        key: ssh_key,
        private_key_enc,
        passphrase_enc,
    })
}

/// Makes a new ed25519 or 4096-bit RSA key, encrypted with `passphrase` when one is given,
/// and parses its OpenSSH text like an imported key.
pub fn generate(
    vault: &Vault,
    name: &str,
    kind: KeyKind,
    passphrase: Option<&str>,
) -> Result<Parsed> {
    let algorithm = match kind {
        KeyKind::Ed25519 => Algorithm::Ed25519,
        KeyKind::Rsa => Algorithm::Rsa { hash: None },
        KeyKind::Ecdsa => return Err(Error::Invalid("only ed25519 and rsa keys can be generated")),
    };
    let failed = |e: russh::keys::ssh_key::Error| Error::Key(e.to_string());
    let mut rng = rand::rng();
    let mut key = PrivateKey::random(&mut rng, algorithm).map_err(failed)?;
    key.set_comment(name.trim());
    let passphrase = passphrase.filter(|p| !p.is_empty());
    if let Some(passphrase) = passphrase {
        key = key.encrypt(&mut rng, passphrase).map_err(failed)?;
    }
    let text = key.to_openssh(LineEnding::LF).map_err(failed)?;
    parse(vault, name, &text, passphrase)
}

/// Stores a key made by [`parse`] or [`generate`].
pub fn insert(conn: &Connection, parsed: Parsed) -> Result<SshKey> {
    let key = parsed.key;
    conn.execute(
        "INSERT INTO keys (id, name, kind, public_key, fingerprint, private_key_enc, passphrase_enc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            key.id,
            key.name,
            key.kind,
            key.public_key,
            key.fingerprint,
            parsed.private_key_enc,
            parsed.passphrase_enc
        ],
    )?;
    Ok(key)
}

/// Decrypted private key text and stored passphrase of a key.
pub fn secret(
    conn: &Connection,
    vault: &Vault,
    id: &str,
) -> Result<(Zeroizing<String>, Option<Zeroizing<String>>)> {
    let (key, passphrase): (Vec<u8>, Option<Vec<u8>>) = conn
        .query_row(
            "SELECT private_key_enc, passphrase_enc FROM keys WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    Ok((
        vault.decrypt_string("keys", "private_key_enc", id, &key)?,
        passphrase
            .map(|p| vault.decrypt_string("keys", "passphrase_enc", id, &p))
            .transpose()?,
    ))
}

/// Deletes a key; hosts that used it keep their row with no key selected.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM keys WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ED25519: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACDhQrscA2vyYAXpyfI0jT+zZdp9nhd2dicensKAn4+46AAAAJhgut0mYLrd
JgAAAAtzc2gtZWQyNTUxOQAAACDhQrscA2vyYAXpyfI0jT+zZdp9nhd2dicensKAn4+46A
AAAEAHQyukVxhT1knmWTXUDSkdBb6CtX13ccmvLRFGwCzvCOFCuxwDa/JgBenJ8jSNP7Nl
2n2eF3Z2Jx6ewoCfj7joAAAADnRlc3RAY29tbWFuZGVyAQIDBAUGBw==
-----END OPENSSH PRIVATE KEY-----
";

    #[test]
    fn import_parses_and_encrypts() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        let vault = Vault::new([2; 32]);

        let key = insert(
            &conn,
            parse(&vault, "laptop", ED25519, Some("unused")).unwrap(),
        )
        .unwrap();
        assert_eq!(key.kind, KeyKind::Ed25519);
        assert_eq!(
            key.fingerprint,
            "SHA256:YvxtgXZbzh7QdfbQ8gW8a8ncrPvVsjK50npXhwBwcBs"
        );
        assert!(key.public_key.starts_with(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOFCuxwDa/JgBenJ8jSNP7Nl2n2eF3Z2Jx6ewoCfj7jo"
        ));
        assert!(!key.has_passphrase);
        assert_eq!(list(&conn).unwrap(), vec![key.clone()]);

        let blob: Vec<u8> = conn
            .query_row(
                "SELECT private_key_enc FROM keys WHERE id = ?1",
                [&key.id],
                |r| r.get(0),
            )
            .unwrap();
        let text = vault
            .decrypt_string("keys", "private_key_enc", &key.id, &blob)
            .unwrap();
        assert_eq!(text.as_str(), ED25519);

        assert!(matches!(
            parse(&vault, "bad", "not a key", None),
            Err(Error::Key(_))
        ));
    }

    #[test]
    fn generated_rsa_key_with_passphrase_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        let vault = Vault::new([4; 32]);

        let generated = generate(&vault, "deploy", KeyKind::Rsa, Some("pa55")).unwrap();
        let key = insert(&conn, generated).unwrap();
        assert_eq!((key.kind, key.has_passphrase), (KeyKind::Rsa, true));
        assert!(key.public_key.starts_with("ssh-rsa ") && key.public_key.ends_with(" deploy"));

        let (text, passphrase) = secret(&conn, &vault, &key.id).unwrap();
        assert_eq!(passphrase.as_deref().map(String::as_str), Some("pa55"));
        assert!(text.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert!(decode_secret_key(&text, None).is_err(), "stored encrypted");
        let decoded = decode_secret_key(&text, Some("pa55")).unwrap();
        assert_eq!(
            decoded.fingerprint(HashAlg::Sha256).to_string(),
            key.fingerprint
        );
        assert_eq!(decoded.key_data().rsa().unwrap().key_size(), 4096);

        let locked = parse(&vault, "locked", &text, None).unwrap();
        assert_eq!(locked.fingerprint(), key.fingerprint);
        assert!(!locked.key.has_passphrase);
    }
}
