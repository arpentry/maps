//! A reader's token: a JWT the API signs when a reader signs in, and a service verifies when
//! the reader spends it.
//!
//! Signed with Ed25519 (`alg: EdDSA`). The API alone holds the private key, so it alone can
//! mint a token; a service holds the public key, so it can check one without asking the API
//! and could not mint one if it tried. No route of this crate's asks for one: a Worker built on
//! it asks for its own routes (see [`crate::admitted`]).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

/// What a verified token says of its reader.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Claims {
    /// The reader's account, as the API's database names it.
    pub sub: String,
    /// Who the reader is to the service: `reader`, or `admin` for whoever runs it. Opens
    /// nothing here; what a reader may use is [`Claims::features`]'.
    pub role: String,
    /// What is open to the reader, as the API names each feature. Why it is, a plan or a
    /// favour, is the API's to know; a service checks for what it serves ([`Claims::grants`]). Empty when
    /// the token does not say, as one signed before plans does not.
    #[serde(default)]
    pub features: Vec<String>,
    /// When the token stops admitting anyone, in seconds since the epoch.
    pub exp: u64,
}

impl Claims {
    /// Whether the token opens `feature` to its reader.
    #[must_use]
    pub fn grants(&self, feature: Feature) -> bool {
        self.features.iter().any(|named| named == feature.name)
    }
}

/// What a service opens only to a reader whose token names it. The API decides which readers
/// those are; a service only asks whether the token says so ([`Claims::grants`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feature {
    /// The name a token gives it.
    pub name: &'static str,
    /// Why a request whose token does not grant it is refused.
    pub refusal: &'static str,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
}

/// The key tokens are verified with, from its 32 bytes in unpadded base64url: the `x` of its
/// JWK. `None` for anything that is not one.
#[must_use]
pub fn public_key(encoded: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = URL_SAFE_NO_PAD
        .decode(encoded.trim())
        .ok()?
        .try_into()
        .ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// The claims of `token` when `key` signed it and it has not expired at `now`, in seconds
/// since the epoch; `None` for any other token, however it fails.
///
/// The algorithm is `EdDSA` whatever the header says. A verifier that let a token name its
/// own algorithm would take `none`, or a key of another kind, at the token's word; the
/// header is read only to refuse a token that claims to be something else.
#[must_use]
pub fn verified(token: &str, key: &VerifyingKey, now: u64) -> Option<Claims> {
    let mut parts = token.split('.');
    let (header, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let stated: Header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    if stated.alg != "EdDSA" {
        return None;
    }
    let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(signature).ok()?).ok()?;
    // What was signed is the first two parts as they were sent, the dot between included.
    let signed = &token[..header.len() + 1 + payload.len()];
    key.verify_strict(signed.as_bytes(), &signature).ok()?;
    let claims: Claims = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    (now < claims.exp).then_some(claims)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// A token as the API would sign it, under `alg`, saying `payload`.
    pub(crate) fn signed(key: &SigningKey, alg: &str, payload: &str) -> String {
        let header = URL_SAFE_NO_PAD.encode(format!(r#"{{"alg":"{alg}","typ":"JWT"}}"#));
        let payload = URL_SAFE_NO_PAD.encode(payload);
        let signature = key.sign(format!("{header}.{payload}").as_bytes());
        format!(
            "{header}.{payload}.{}",
            URL_SAFE_NO_PAD.encode(signature.to_bytes())
        )
    }

    pub(crate) fn keys() -> (SigningKey, VerifyingKey) {
        let signing = SigningKey::from_bytes(&[7; 32]);
        let verifying = signing.verifying_key();
        (signing, verifying)
    }

    const ADMIN: &str = r#"{"sub":"a1","role":"admin","features":["beta"],"iat":1000,"exp":2000}"#;

    #[test]
    fn verifies_a_token_the_key_signed() {
        let (signing, verifying) = keys();
        let claims = verified(&signed(&signing, "EdDSA", ADMIN), &verifying, 1500).unwrap();
        assert_eq!(
            claims,
            Claims {
                sub: "a1".to_owned(),
                role: "admin".to_owned(),
                features: vec!["beta".to_owned()],
                exp: 2000
            }
        );
    }

    #[test]
    fn reads_the_key_as_its_jwk_states_it() {
        let (_, verifying) = keys();
        let encoded = URL_SAFE_NO_PAD.encode(verifying.as_bytes());
        assert_eq!(public_key(&encoded), Some(verifying));
        assert_eq!(public_key(&format!(" {encoded}\n")), Some(verifying));
        assert_eq!(public_key("not a key"), None);
        assert_eq!(public_key(&URL_SAFE_NO_PAD.encode([1; 31])), None);
    }

    #[test]
    fn refuses_every_other_token() {
        let (signing, verifying) = keys();
        let good = signed(&signing, "EdDSA", ADMIN);
        let other = SigningKey::from_bytes(&[8; 32]);
        let (head, rest) = good.split_once('.').unwrap();
        let (_, signature) = rest.split_once('.').unwrap();
        let forged = format!(
            "{head}.{}.{signature}",
            URL_SAFE_NO_PAD.encode(ADMIN.replace("a1", "a2"))
        );
        for (why, token, now) in [
            ("expired", good.clone(), 2000),
            ("another key", signed(&other, "EdDSA", ADMIN), 1500),
            ("another algorithm", signed(&signing, "HS256", ADMIN), 1500),
            ("no algorithm", signed(&signing, "none", ADMIN), 1500),
            ("a payload it did not sign", forged, 1500),
            (
                "no signature",
                format!("{head}.{}.", rest.split_once('.').unwrap().0),
                1500,
            ),
            ("a fourth part", format!("{good}.x"), 1500),
            (
                "no expiry",
                signed(&signing, "EdDSA", r#"{"sub":"a1","role":"admin"}"#),
                1500,
            ),
            ("not a token", "x".to_owned(), 1500),
        ] {
            assert_eq!(verified(&token, &verifying, now), None, "{why}");
        }
    }
}
