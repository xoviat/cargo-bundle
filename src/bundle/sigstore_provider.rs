//! Pure-Rust cryptographic backend for `sigstore-crypto`.
//!
//! Keyless Sigstore signing (`sigstore-sign`) pulls in `sigstore-crypto`,
//! whose default backend is `aws-lc-rs` and therefore the C library
//! `aws-lc-sys`. That is a C/C++/assembly build which, on MSVC targets,
//! additionally requires NASM, and it is the only reason cargo-bundle would
//! need a second TLS/crypto stack alongside its `native-tls` based HTTP
//! clients.
//!
//! Instead of building AWS-LC, this module registers a [`CryptoProvider`]
//! implemented with the RustCrypto crates that are already in the dependency
//! tree (`sha2`, `p256`, `p384`, `p521`, `ed25519-dalek`, `rsa`), and
//! `sigstore-sign` is depended upon without its `aws-lc-rs` feature.
//!
//! Verification coverage matches the built-in backend for everything the
//! production Sigstore trust root uses: ECDSA P-256/P-384/P-521, Ed25519
//! (pure and prehashed), RSA PKCS#1 v1.5 and PSS, and SHA-256/384/512. Key
//! generation and PKCS#8 loading cover ECDSA P-256, which is what
//! `sigstore-sign` uses for its ephemeral signing key. ML-DSA is not
//! implemented and reports [`Error::UnsupportedAlgorithm`].

use ed25519_dalek::{Signature as Ed25519Signature, VerifyingKey as Ed25519VerifyingKey};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use p256::ecdsa::{
    DerSignature as P256DerSignature, Signature as P256Signature, SigningKey as P256SigningKey,
    VerifyingKey as P256VerifyingKey,
};
use p384::ecdsa::{DerSignature as P384DerSignature, VerifyingKey as P384VerifyingKey};
use p521::ecdsa::{DerSignature as P521DerSignature, VerifyingKey as P521VerifyingKey};
use rsa::pkcs1::DecodeRsaPublicKey;
use sha2::{Digest, Sha256, Sha384, Sha512};
use sigstore_crypto::provider::{CryptoProvider, HashContext, SigningKeyPair};
use sigstore_crypto::{Error, KeyAlgorithm, Result, SigningScheme};
use sigstore_types::HashAlgorithm;

/// Ed25519ph domain separation prefix `dom2(1, "")` (RFC 8032 §5.1).
const ED25519PH_DOM2: [u8; 34] = *b"SigEd25519 no Ed25519 collisions\x01\x00";

/// The RustCrypto-backed [`CryptoProvider`].
#[derive(Clone, Copy, Debug)]
struct RustCryptoProvider;

static PROVIDER: RustCryptoProvider = RustCryptoProvider;

/// Registers [`PROVIDER`] as `sigstore-crypto`'s process-wide default.
///
/// Must run before the first Sigstore operation. Calling it more than once is
/// harmless: an already-installed provider is equivalent, so the error from a
/// second registration is ignored.
pub(crate) fn install() {
    let _ = sigstore_crypto::install_default_provider(&PROVIDER);
}

/// A SHA-2 hash state produced by [`RustCryptoProvider::hash`].
enum Sha2Hash {
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
}

impl HashContext for Sha2Hash {
    fn update(&mut self, data: &[u8]) {
        match self {
            Self::Sha256(hash) => hash.update(data),
            Self::Sha384(hash) => hash.update(data),
            Self::Sha512(hash) => hash.update(data),
        }
    }

    fn finalize(self: Box<Self>) -> Vec<u8> {
        match *self {
            Self::Sha256(hash) => hash.finalize().to_vec(),
            Self::Sha384(hash) => hash.finalize().to_vec(),
            Self::Sha512(hash) => hash.finalize().to_vec(),
        }
    }
}

fn hash_bytes(algorithm: HashAlgorithm, data: &[u8]) -> Result<Vec<u8>> {
    Ok(match algorithm {
        HashAlgorithm::Sha2256 => Sha256::digest(data).to_vec(),
        HashAlgorithm::Sha2384 => Sha384::digest(data).to_vec(),
        HashAlgorithm::Sha2512 => Sha512::digest(data).to_vec(),
        other => {
            return Err(Error::UnsupportedAlgorithm(format!(
                "cannot compute {other} digests"
            )));
        }
    })
}

fn signature_error(scheme: SigningScheme) -> Error {
    Error::SignatureInvalid { scheme }
}

fn invalid_key(description: &str) -> Error {
    Error::InvalidKey(description.to_string())
}

/// Verify an Ed25519 (or Ed25519ph) signature over `message`.
///
/// For `prehashed`, `message` is the raw SHA-512 prehash, which is signed
/// after the RFC 8032 domain separation prefix.
fn verify_ed25519(
    scheme: SigningScheme,
    spki_pubkey_bytes: &[u8],
    message: &[u8],
    signature: &[u8],
    prehashed: bool,
) -> Result<()> {
    let raw_key: [u8; 32] = spki_pubkey_bytes
        .try_into()
        .map_err(|_| invalid_key("invalid Ed25519 public key"))?;
    let key = Ed25519VerifyingKey::from_bytes(&raw_key)
        .map_err(|_| invalid_key("invalid Ed25519 public key"))?;
    let signature = Ed25519Signature::from_slice(signature).map_err(|_| signature_error(scheme))?;

    let message = if prehashed {
        let mut message_with_prefix = Vec::with_capacity(ED25519PH_DOM2.len() + message.len());
        message_with_prefix.extend_from_slice(&ED25519PH_DOM2);
        message_with_prefix.extend_from_slice(message);
        message_with_prefix
    } else {
        message.to_vec()
    };

    key.verify_strict(&message, &signature)
        .map_err(|_| signature_error(scheme))
}

fn unsupported_scheme(scheme: SigningScheme, reason: &str) -> Error {
    Error::UnsupportedAlgorithm(format!("Scheme {scheme:?} {reason}"))
}

impl CryptoProvider for RustCryptoProvider {
    fn hash(&self, algorithm: HashAlgorithm) -> Result<Box<dyn HashContext>> {
        Ok(match algorithm {
            HashAlgorithm::Sha2256 => Box::new(Sha2Hash::Sha256(Sha256::new())),
            HashAlgorithm::Sha2384 => Box::new(Sha2Hash::Sha384(Sha384::new())),
            HashAlgorithm::Sha2512 => Box::new(Sha2Hash::Sha512(Sha512::new())),
            other => {
                return Err(Error::UnsupportedAlgorithm(format!(
                    "cannot compute {other} digests"
                )));
            }
        })
    }

    fn sha256(&self, data: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(data);
        let mut result = [0u8; 32];
        result.copy_from_slice(&digest);
        result
    }

    fn sha384(&self, data: &[u8]) -> [u8; 48] {
        let digest = Sha384::digest(data);
        let mut result = [0u8; 48];
        result.copy_from_slice(&digest);
        result
    }

    fn sha512(&self, data: &[u8]) -> [u8; 64] {
        let digest = Sha512::digest(data);
        let mut result = [0u8; 64];
        result.copy_from_slice(&digest);
        result
    }

    fn verify_raw(
        &self,
        scheme: SigningScheme,
        spki_pubkey_bytes: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> Result<()> {
        match scheme {
            SigningScheme::Ed25519 => {
                verify_ed25519(scheme, spki_pubkey_bytes, data, signature, false)
            }
            SigningScheme::Ed25519Ph => {
                let prehash = self.sha512(data);
                verify_ed25519(scheme, spki_pubkey_bytes, &prehash, signature, true)
            }
            scheme => {
                let hash_algorithm = scheme.hash_algorithm().ok_or_else(|| {
                    unsupported_scheme(scheme, "does not support message hashing")
                })?;
                let digest = hash_bytes(hash_algorithm, data)?;
                self.verify_prehashed(scheme, spki_pubkey_bytes, &digest, signature)
            }
        }
    }

    fn verify_prehashed(
        &self,
        scheme: SigningScheme,
        spki_pubkey_bytes: &[u8],
        digest: &[u8],
        signature: &[u8],
    ) -> Result<()> {
        match scheme {
            SigningScheme::EcdsaP256Sha256 | SigningScheme::EcdsaP256Sha384 => {
                let key = P256VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|_| invalid_key("invalid ECDSA P-256 public key"))?;
                let signature =
                    P256DerSignature::from_bytes(signature).map_err(|_| signature_error(scheme))?;
                key.verify_prehash(digest, &signature)
                    .map_err(|_| signature_error(scheme))
            }
            SigningScheme::EcdsaP384Sha256 | SigningScheme::EcdsaP384Sha384 => {
                let key = P384VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|_| invalid_key("invalid ECDSA P-384 public key"))?;
                let signature =
                    P384DerSignature::from_bytes(signature).map_err(|_| signature_error(scheme))?;
                key.verify_prehash(digest, &signature)
                    .map_err(|_| signature_error(scheme))
            }
            SigningScheme::EcdsaP521Sha512 => {
                let key = P521VerifyingKey::from_sec1_bytes(spki_pubkey_bytes)
                    .map_err(|_| invalid_key("invalid ECDSA P-521 public key"))?;
                let signature =
                    P521DerSignature::from_bytes(signature).map_err(|_| signature_error(scheme))?;
                key.verify_prehash(digest, &signature)
                    .map_err(|_| signature_error(scheme))
            }
            SigningScheme::Ed25519 => Err(unsupported_scheme(
                scheme,
                "does not support prehashed verification",
            )),
            SigningScheme::Ed25519Ph => {
                verify_ed25519(scheme, spki_pubkey_bytes, digest, signature, true)
            }
            SigningScheme::RsaPssSha256
            | SigningScheme::RsaPssSha384
            | SigningScheme::RsaPssSha512
            | SigningScheme::RsaPkcs1Sha256
            | SigningScheme::RsaPkcs1Sha384
            | SigningScheme::RsaPkcs1Sha512 => {
                use rsa::pkcs1v15::Pkcs1v15Sign;
                use rsa::pss::Pss;

                let key = rsa::PublicKey::from_pkcs1_der(spki_pubkey_bytes)
                    .map_err(|_| invalid_key("invalid RSA public key"))?;
                let result = match scheme {
                    SigningScheme::RsaPssSha256 => {
                        key.verify(Pss::<Sha256>::new(), digest, signature)
                    }
                    SigningScheme::RsaPssSha384 => {
                        key.verify(Pss::<Sha384>::new(), digest, signature)
                    }
                    SigningScheme::RsaPssSha512 => {
                        key.verify(Pss::<Sha512>::new(), digest, signature)
                    }
                    SigningScheme::RsaPkcs1Sha256 => {
                        key.verify(Pkcs1v15Sign::new::<Sha256>(), digest, signature)
                    }
                    SigningScheme::RsaPkcs1Sha384 => {
                        key.verify(Pkcs1v15Sign::new::<Sha384>(), digest, signature)
                    }
                    SigningScheme::RsaPkcs1Sha512 => {
                        key.verify(Pkcs1v15Sign::new::<Sha512>(), digest, signature)
                    }
                    _ => unreachable!("RSA scheme matched above"),
                };
                result.map_err(|_| signature_error(scheme))
            }
            scheme => Err(unsupported_scheme(
                scheme,
                "is not supported by the RustCrypto provider",
            )),
        }
    }

    fn generate_key_pair(&self, algorithm: KeyAlgorithm) -> Result<Box<dyn SigningKeyPair>> {
        match algorithm {
            KeyAlgorithm::EcdsaP256 => Ok(Box::new(P256KeyPair::generate()?)),
            other => Err(Error::UnsupportedAlgorithm(format!(
                "key generation is not supported for {other:?}"
            ))),
        }
    }

    fn key_pair_from_pkcs8_der(&self, pkcs8: &[u8]) -> Result<Box<dyn SigningKeyPair>> {
        Ok(Box::new(P256KeyPair::from_pkcs8_der(pkcs8)?))
    }
}

/// An ECDSA P-256 signing key, the algorithm `sigstore-sign` uses for its
/// ephemeral keys.
struct P256KeyPair {
    key: P256SigningKey,
    public_key: Vec<u8>,
}

impl P256KeyPair {
    fn new(key: P256SigningKey) -> Self {
        // `PointCompression` for NIST P-256 is uncompressed, so this is the
        // `0x04 || X || Y` SEC1 point that `sigstore-crypto` expects.
        let public_key = key.verifying_key().to_sec1_bytes().to_vec();
        Self { key, public_key }
    }

    fn generate() -> Result<Self> {
        use p256::elliptic_curve::Generate;

        P256SigningKey::try_generate()
            .map(Self::new)
            .map_err(|_| Error::KeyGeneration("failed to generate ECDSA P-256 key".to_string()))
    }

    fn from_pkcs8_der(pkcs8: &[u8]) -> Result<Self> {
        let secret = p256::SecretKey::from_der(pkcs8)
            .map_err(|error| Error::InvalidKeyFormat(error.to_string()))?;
        Ok(Self::new(P256SigningKey::from(secret)))
    }
}

impl SigningKeyPair for P256KeyPair {
    fn algorithm(&self) -> KeyAlgorithm {
        KeyAlgorithm::EcdsaP256
    }

    fn public_key_bytes(&self) -> &[u8] {
        &self.public_key
    }

    fn sign_raw(&self, data: &[u8]) -> Result<Vec<u8>> {
        // The P-256 default digest is SHA-256, i.e. the default signing
        // scheme `EcdsaP256Sha256`, and `sigstore-crypto` expects ASN.1 DER
        // encoded signatures.
        let signature: P256Signature = self.key.sign(data);
        Ok(P256DerSignature::from(signature).to_bytes().to_vec())
    }

    fn sign_prehashed(&self, digest: &[u8]) -> Result<Vec<u8>> {
        let signature: P256DerSignature = self
            .key
            .sign_prehash(digest)
            .map_err(|_| Error::Signing("invalid SHA-256 digest".to_string()))?;
        Ok(signature.to_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::elliptic_curve::Generate as _;

    const MESSAGE: &[u8] = b"cargo-bundle sigstore provider test";

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn install_registers_the_provider() {
        install();
        assert!(sigstore_crypto::try_default_provider().is_some());
    }

    #[test]
    fn sha2_vectors() {
        let provider = PROVIDER;
        assert_eq!(
            hex(&provider.sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&provider.sha384(b"abc")),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed\
             8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hex(&provider.sha512(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn streaming_hash_matches_one_shot() {
        let provider = PROVIDER;
        for algorithm in [
            HashAlgorithm::Sha2256,
            HashAlgorithm::Sha2384,
            HashAlgorithm::Sha2512,
        ] {
            let mut context = provider.hash(algorithm).expect("hash context");
            context.update(&MESSAGE[..7]);
            context.update(&MESSAGE[7..]);
            let streamed = context.finalize();
            assert_eq!(streamed, hash_bytes(algorithm, MESSAGE).expect("digest"));
        }
    }

    #[test]
    fn p256_sign_and_verify_roundtrip() {
        let provider = PROVIDER;
        let key_pair = provider
            .generate_key_pair(KeyAlgorithm::EcdsaP256)
            .expect("P-256 key generation");
        assert_eq!(key_pair.algorithm(), KeyAlgorithm::EcdsaP256);
        assert_eq!(key_pair.public_key_bytes().len(), 65);

        let signature = key_pair.sign_raw(MESSAGE).expect("signature");
        provider
            .verify_raw(
                SigningScheme::EcdsaP256Sha256,
                key_pair.public_key_bytes(),
                MESSAGE,
                &signature,
            )
            .expect("verification");

        let digest = provider.sha256(MESSAGE);
        let signature = key_pair.sign_prehashed(&digest).expect("signature");
        provider
            .verify_prehashed(
                SigningScheme::EcdsaP256Sha256,
                key_pair.public_key_bytes(),
                &digest,
                &signature,
            )
            .expect("prehashed verification");

        let mut tampered = MESSAGE.to_vec();
        tampered[0] ^= 0x1;
        assert!(
            provider
                .verify_raw(
                    SigningScheme::EcdsaP256Sha256,
                    key_pair.public_key_bytes(),
                    &tampered,
                    &signature,
                )
                .is_err(),
            "a signature over different data must not verify"
        );
    }

    #[test]
    fn p256_pkcs8_roundtrip() {
        let provider = PROVIDER;
        let key = P256SigningKey::generate();
        let secret = p256::SecretKey::from(key.clone());
        let document = p256::pkcs8::EncodePrivateKey::to_pkcs8_der(&secret).expect("PKCS#8");

        let key_pair = provider
            .key_pair_from_pkcs8_der(document.as_bytes())
            .expect("PKCS#8 import");
        assert_eq!(
            key_pair.public_key_bytes(),
            key.verifying_key().to_sec1_bytes().as_ref()
        );

        let signature = key_pair.sign_raw(MESSAGE).expect("signature");
        provider
            .verify_raw(
                SigningScheme::EcdsaP256Sha256,
                key_pair.public_key_bytes(),
                MESSAGE,
                &signature,
            )
            .expect("verification");
    }

    #[test]
    fn p384_and_p521_signatures_verify() {
        let provider = PROVIDER;

        let key = p384::ecdsa::SigningKey::generate();
        let compact: p384::ecdsa::Signature = key.sign(MESSAGE);
        let signature: P384DerSignature = compact.into();
        provider
            .verify_raw(
                SigningScheme::EcdsaP384Sha384,
                &key.verifying_key().to_sec1_bytes(),
                MESSAGE,
                &signature.to_bytes(),
            )
            .expect("P-384 verification");

        let key = p521::ecdsa::SigningKey::generate();
        let compact: p521::ecdsa::Signature = key.sign(MESSAGE);
        let signature: P521DerSignature = compact.into();
        provider
            .verify_raw(
                SigningScheme::EcdsaP521Sha512,
                &key.verifying_key().to_sec1_bytes(),
                MESSAGE,
                &signature.to_bytes(),
            )
            .expect("P-521 verification");
    }

    #[test]
    fn ed25519_signatures_verify() {
        let provider = PROVIDER;
        let secret = [7u8; 32];
        let key = ed25519_dalek::SigningKey::from_bytes(&secret);
        let public_key = key.verifying_key().to_bytes();

        let signature: Ed25519Signature = key.sign(MESSAGE);
        provider
            .verify_raw(
                SigningScheme::Ed25519,
                &public_key,
                MESSAGE,
                &signature.to_bytes(),
            )
            .expect("Ed25519 verification");

        // Ed25519ph signs the SHA-512 prehash of the message (after the RFC
        // 8032 domain separator); `verify_raw` hashes `MESSAGE` itself.
        let prehash = provider.sha512(MESSAGE);
        let mut prehashed_message = ED25519PH_DOM2.to_vec();
        prehashed_message.extend_from_slice(&prehash);
        let signature: Ed25519Signature = key.sign(&prehashed_message);
        provider
            .verify_raw(
                SigningScheme::Ed25519Ph,
                &public_key,
                MESSAGE,
                &signature.to_bytes(),
            )
            .expect("Ed25519ph verification");
    }

    #[test]
    fn rsa_signatures_verify() {
        let provider = PROVIDER;
        let key = rsa::PrivateKey::generate();
        let public_key = rsa::pkcs1::EncodeRsaPublicKey::to_pkcs1_der(&key.to_public_key())
            .expect("PKCS#1 public key")
            .as_bytes()
            .to_vec();
        let digest = provider.sha256(MESSAGE);

        let signature = key
            .sign(rsa::pkcs1v15::Pkcs1v15Sign::new::<Sha256>(), &digest)
            .expect("RSA PKCS#1 v1.5 signature");
        provider
            .verify_prehashed(
                SigningScheme::RsaPkcs1Sha256,
                &public_key,
                &digest,
                &signature,
            )
            .expect("RSA PKCS#1 v1.5 verification");

        let signature = key
            .sign(rsa::pss::Pss::<Sha256>::new(), &digest)
            .expect("RSA-PSS signature");
        provider
            .verify_prehashed(
                SigningScheme::RsaPssSha256,
                &public_key,
                &digest,
                &signature,
            )
            .expect("RSA-PSS verification");
    }

    #[test]
    fn ml_dsa_is_reported_as_unsupported() {
        let provider = PROVIDER;
        let error = provider
            .verify_raw(SigningScheme::MlDsa44, &[], MESSAGE, &[])
            .expect_err("ML-DSA verification is not implemented");
        assert!(matches!(error, Error::UnsupportedAlgorithm(_)));
    }
}
