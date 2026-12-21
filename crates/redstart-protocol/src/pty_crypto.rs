//! End-to-end encrypted PTY handshake, key derivation, and AES-256-GCM framing.
//!
//! Cryptographic primitive choices mirror browser `WebCrypto` (`crypto.subtle`) bit-for-bit:
//! - Key exchange: Ephemeral ECDH over NIST P-256 (`secp256r1`), 65-byte uncompressed SEC1 points.
//! - Key derivation: HKDF-SHA256 with `salt = client_salt (32B) || server_salt (32B)` and
//!   transcript-bound `info` labels (`SHA-256("redstart-pty-v1" || c_pub || s_pub || c_salt || s_salt)`).
//! - AEAD: AES-256-GCM with 12-byte nonces `iv_prefix (4B) || seq (u64 BE)`, strictly monotonic
//!   per-direction sequence numbers starting at `0`, and 9-byte AAD `dir_byte || seq (u64 BE)`.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hkdf::Hkdf;
use p256::PublicKey;
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::rand_core::{TryCryptoRng, TryRng};
use p256::elliptic_curve::sec1::ToSec1Point;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::pty_frames::{
    MAX_PTY_PLAINTEXT_BYTES, MAX_PTY_WIRE_FRAME_BYTES, PTY_PROTOCOL_VERSION, PtyClientHello,
    PtyCryptoError, PtyFrame, clamp_pty_dimensions,
};

const TRANSCRIPT_DOMAIN: &[u8] = b"redstart-pty-v1";
const INFO_C2S_KEY: &[u8] = b"redstart-pty-v1-c2s-key";
const INFO_S2C_KEY: &[u8] = b"redstart-pty-v1-s2c-key";
const INFO_C2S_IV: &[u8] = b"redstart-pty-v1-c2s-iv";
const INFO_S2C_IV: &[u8] = b"redstart-pty-v1-s2c-iv";

const DIR_C2S: u8 = b'C';
const DIR_S2C: u8 = b'S';

/// Role in a `/ws/pty` E2EE session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtyRole {
    Client,
    Server,
}

/// Ephemeral client or server keypair + random salt awaiting the peer's hello.
pub struct PtyHandshakeKeypair {
    secret: EphemeralSecret,
    pub_sec1: [u8; 65],
    salt: [u8; 32],
}

struct OsTryRng;

impl TryRng for OsTryRng {
    type Error = getrandom::Error;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut buf = [0u8; 4];
        getrandom::fill(&mut buf)?;
        Ok(u32::from_le_bytes(buf))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut buf = [0u8; 8];
        getrandom::fill(&mut buf)?;
        Ok(u64::from_le_bytes(buf))
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        getrandom::fill(dest)
    }
}

impl TryCryptoRng for OsTryRng {}

impl PtyHandshakeKeypair {
    /// Generates a fresh ephemeral P-256 keypair and 32-byte random salt via the OS CSPRNG.
    pub fn generate() -> Result<Self, PtyCryptoError> {
        let mut salt = [0u8; 32];
        getrandom::fill(&mut salt).map_err(|_| PtyCryptoError::RandomFailure)?;

        let secret = EphemeralSecret::try_generate_from_rng(&mut OsTryRng)
            .map_err(|_| PtyCryptoError::RandomFailure)?;

        let encoded = secret.public_key().to_sec1_point(false);
        let pub_bytes = encoded.as_bytes();
        if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
            return Err(PtyCryptoError::InvalidPublicKey);
        }
        let mut pub_sec1 = [0u8; 65];
        pub_sec1.copy_from_slice(pub_bytes);

        Ok(Self {
            secret,
            pub_sec1,
            salt,
        })
    }

    /// Returns the base64-encoded 65-byte uncompressed SEC1 public key.
    #[must_use]
    pub fn pub_key_b64(&self) -> String {
        BASE64.encode(self.pub_sec1)
    }

    /// Returns the base64-encoded 32-byte random salt.
    #[must_use]
    pub fn salt_b64(&self) -> String {
        BASE64.encode(self.salt)
    }

    /// Builds a `PtyClientHello` JSON message for this ephemeral client keypair.
    #[must_use]
    pub fn build_client_hello(&self, cols: u16, rows: u16, cwd: Option<String>) -> PtyClientHello {
        let (cols, rows) = clamp_pty_dimensions(cols, rows);
        PtyClientHello {
            msg_type: "client_hello".to_owned(),
            v: PTY_PROTOCOL_VERSION,
            pub_key: self.pub_key_b64(),
            salt: self.salt_b64(),
            cols,
            rows,
            cwd,
            resume_session_id: None,
            resume_token: None,
            label: None,
            persistent: None,
        }
    }

    /// Builds a `PtyClientHello` requesting a labeled, optionally persistent Private Shell tab.
    #[must_use]
    pub fn build_tab_client_hello(
        &self,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        label: Option<String>,
        persistent: bool,
    ) -> PtyClientHello {
        let mut hello = self.build_client_hello(cols, rows, cwd);
        hello.label = label;
        hello.persistent = Some(persistent);
        hello
    }

    /// Builds a `PtyClientHello` requesting resumption of a detached PTY session with a fresh
    /// ephemeral ECDH keypair and single-use resume token.
    #[must_use]
    pub fn build_resume_client_hello(
        &self,
        cols: u16,
        rows: u16,
        cwd: Option<String>,
        session_id: String,
        resume_token: String,
    ) -> PtyClientHello {
        let mut hello = self.build_client_hello(cols, rows, cwd);
        hello.resume_session_id = Some(session_id);
        hello.resume_token = Some(resume_token);
        hello
    }

    /// Completes the ECDH + HKDF-SHA256 handshake and yields a bidirectional AEAD cipher state
    /// plus the short visual verification fingerprint (`XXXX-XXXX`).
    pub fn finish(
        self,
        role: PtyRole,
        peer_pub_b64: &str,
        peer_salt_b64: &str,
    ) -> Result<(PtyCipherState, String), PtyCryptoError> {
        let peer_pub_raw = decode_pub_key_b64(peer_pub_b64)?;
        let peer_salt = decode_salt_b64(peer_salt_b64)?;
        let peer_pk = PublicKey::from_sec1_bytes(&peer_pub_raw)
            .map_err(|_| PtyCryptoError::InvalidPublicKey)?;

        let shared = self.secret.diffie_hellman(&peer_pk);
        let mut ikm = [0u8; 32];
        ikm.copy_from_slice(shared.raw_secret_bytes().as_slice());

        let (client_pub, server_pub, client_salt, server_salt) = match role {
            PtyRole::Client => (self.pub_sec1, peer_pub_raw, self.salt, peer_salt),
            PtyRole::Server => (peer_pub_raw, self.pub_sec1, peer_salt, self.salt),
        };

        let result = derive_cipher_state_from_shared(
            role,
            &ikm,
            &client_pub,
            &server_pub,
            &client_salt,
            &server_salt,
        );
        ikm.zeroize();
        result
    }
}

/// Derives AEAD session keys and fingerprint directly from a 32-byte shared secret and handshake
/// transcript inputs (exposed for cross-implementation `WebCrypto` test vectors).
pub fn derive_cipher_state_from_shared(
    role: PtyRole,
    shared_secret: &[u8; 32],
    client_pub: &[u8; 65],
    server_pub: &[u8; 65],
    client_salt: &[u8; 32],
    server_salt: &[u8; 32],
) -> Result<(PtyCipherState, String), PtyCryptoError> {
    let mut transcript_hasher = Sha256::new();
    transcript_hasher.update(TRANSCRIPT_DOMAIN);
    transcript_hasher.update(client_pub);
    transcript_hasher.update(server_pub);
    transcript_hasher.update(client_salt);
    transcript_hasher.update(server_salt);
    let transcript_hash: [u8; 32] = transcript_hasher.finalize().into();

    let mut hkdf_salt = [0u8; 64];
    hkdf_salt[..32].copy_from_slice(client_salt);
    hkdf_salt[32..].copy_from_slice(server_salt);

    let hk = Hkdf::<Sha256>::new(Some(&hkdf_salt), shared_secret);
    let mut c2s_key = [0u8; 32];
    let mut s2c_key = [0u8; 32];
    let mut c2s_iv = [0u8; 4];
    let mut s2c_iv = [0u8; 4];

    expand_labeled(&hk, INFO_C2S_KEY, &transcript_hash, &mut c2s_key)?;
    expand_labeled(&hk, INFO_S2C_KEY, &transcript_hash, &mut s2c_key)?;
    expand_labeled(&hk, INFO_C2S_IV, &transcript_hash, &mut c2s_iv)?;
    expand_labeled(&hk, INFO_S2C_IV, &transcript_hash, &mut s2c_iv)?;

    let (mut send_key, mut recv_key, send_iv_prefix, recv_iv_prefix, send_dir, recv_dir) =
        match role {
            PtyRole::Client => (c2s_key, s2c_key, c2s_iv, s2c_iv, DIR_C2S, DIR_S2C),
            PtyRole::Server => (s2c_key, c2s_key, s2c_iv, c2s_iv, DIR_S2C, DIR_C2S),
        };
    c2s_key.zeroize();
    s2c_key.zeroize();
    c2s_iv.zeroize();
    s2c_iv.zeroize();

    let mut send_aead_key = Key::<Aes256Gcm>::from(send_key);
    let mut recv_aead_key = Key::<Aes256Gcm>::from(recv_key);
    let send_cipher = Aes256Gcm::new(&send_aead_key);
    let recv_cipher = Aes256Gcm::new(&recv_aead_key);
    send_key.zeroize();
    recv_key.zeroize();
    send_aead_key.zeroize();
    recv_aead_key.zeroize();

    let fingerprint = format!(
        "{:02X}{:02X}-{:02X}{:02X}",
        transcript_hash[0], transcript_hash[1], transcript_hash[2], transcript_hash[3]
    );

    Ok((
        PtyCipherState {
            seal: PtySealHalf {
                cipher: send_cipher,
                iv_prefix: send_iv_prefix,
                dir: send_dir,
                seq: 0,
            },
            open: PtyOpenHalf {
                cipher: recv_cipher,
                iv_prefix: recv_iv_prefix,
                dir: recv_dir,
                seq: 0,
            },
        },
        fingerprint,
    ))
}

/// Bidirectional AES-256-GCM state for an active `/ws/pty` connection.
///
/// With `aes-gcm`'s `zeroize` feature enabled, both `Aes256Gcm` round-key schedules and the IV
/// prefixes are wiped when dropped.
pub struct PtyCipherState {
    seal: PtySealHalf,
    open: PtyOpenHalf,
}

/// Outbound (encrypting) half of a split `PtyCipherState`.
pub struct PtySealHalf {
    cipher: Aes256Gcm,
    iv_prefix: [u8; 4],
    dir: u8,
    seq: u64,
}

impl Drop for PtySealHalf {
    fn drop(&mut self) {
        self.iv_prefix.zeroize();
    }
}

impl PtySealHalf {
    /// Encrypts a `PtyFrame` into a wire-ready binary WebSocket frame.
    pub fn seal_frame(&mut self, frame: &PtyFrame) -> Result<Vec<u8>, PtyCryptoError> {
        let mut pt = frame.encode()?;
        let res = self.seal_raw(&pt);
        pt.zeroize();
        res
    }

    fn seal_raw(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, PtyCryptoError> {
        if plaintext.len() > MAX_PTY_PLAINTEXT_BYTES {
            return Err(PtyCryptoError::FrameTooLarge);
        }
        let seq = self.seq;
        let next_seq = seq.checked_add(1).ok_or(PtyCryptoError::SequenceOverflow)?;

        let nonce_bytes = build_nonce(self.iv_prefix, seq);
        let aad = build_aad(self.dir, seq);
        let ct = self
            .cipher
            .encrypt(
                &Nonce::from(nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| PtyCryptoError::EncryptFailed)?;

        self.seq = next_seq;
        let mut wire = Vec::with_capacity(8 + ct.len());
        wire.extend_from_slice(&seq.to_be_bytes());
        wire.extend_from_slice(&ct);
        Ok(wire)
    }
}

/// Inbound (decrypting) half of a split `PtyCipherState`.
pub struct PtyOpenHalf {
    cipher: Aes256Gcm,
    iv_prefix: [u8; 4],
    dir: u8,
    seq: u64,
}

impl Drop for PtyOpenHalf {
    fn drop(&mut self) {
        self.iv_prefix.zeroize();
    }
}

impl PtyOpenHalf {
    /// Decrypts and verifies a wire binary WebSocket frame into a `PtyFrame`.
    pub fn open_frame(&mut self, wire: &[u8]) -> Result<PtyFrame, PtyCryptoError> {
        let mut pt = self.open_raw(wire)?;
        let res = PtyFrame::decode(&pt);
        pt.zeroize();
        res
    }

    fn open_raw(&mut self, wire: &[u8]) -> Result<Vec<u8>, PtyCryptoError> {
        if wire.len() > MAX_PTY_WIRE_FRAME_BYTES {
            return Err(PtyCryptoError::FrameTooLarge);
        }
        if wire.len() < 8 + 16 {
            return Err(PtyCryptoError::FrameTooShort);
        }
        let seq = u64::from_be_bytes([
            wire[0], wire[1], wire[2], wire[3], wire[4], wire[5], wire[6], wire[7],
        ]);
        if seq != self.seq {
            return Err(PtyCryptoError::SequenceMismatch {
                expected: self.seq,
                got: seq,
            });
        }
        let next_seq = seq.checked_add(1).ok_or(PtyCryptoError::SequenceOverflow)?;

        let nonce_bytes = build_nonce(self.iv_prefix, seq);
        let aad = build_aad(self.dir, seq);
        let pt = self
            .cipher
            .decrypt(
                &Nonce::from(nonce_bytes),
                Payload {
                    msg: &wire[8..],
                    aad: &aad,
                },
            )
            .map_err(|_| PtyCryptoError::DecryptFailed)?;

        self.seq = next_seq;
        Ok(pt)
    }
}

impl PtyCipherState {
    /// Splits this cipher state into independent outbound (`PtySealHalf`) and inbound
    /// (`PtyOpenHalf`) halves so full-duplex WebSocket send/recv loops never block each other.
    #[must_use]
    pub fn into_split(self) -> (PtySealHalf, PtyOpenHalf) {
        (self.seal, self.open)
    }

    /// Encrypts a `PtyFrame` into a wire-ready binary WebSocket frame.
    pub fn seal_frame(&mut self, frame: &PtyFrame) -> Result<Vec<u8>, PtyCryptoError> {
        self.seal.seal_frame(frame)
    }

    /// Decrypts and verifies a wire binary WebSocket frame into a `PtyFrame`.
    pub fn open_frame(&mut self, wire: &[u8]) -> Result<PtyFrame, PtyCryptoError> {
        self.open.open_frame(wire)
    }
}

fn expand_labeled(
    hk: &Hkdf<Sha256>,
    label: &[u8],
    transcript_hash: &[u8; 32],
    out: &mut [u8],
) -> Result<(), PtyCryptoError> {
    let mut info = Vec::with_capacity(label.len() + transcript_hash.len());
    info.extend_from_slice(label);
    info.extend_from_slice(transcript_hash);
    hk.expand(&info, out)
        .map_err(|_| PtyCryptoError::KeyDerivationFailed)
}

fn build_nonce(prefix: [u8; 4], seq: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..4].copy_from_slice(&prefix);
    nonce[4..].copy_from_slice(&seq.to_be_bytes());
    nonce
}

fn build_aad(dir: u8, seq: u64) -> [u8; 9] {
    let mut aad = [0u8; 9];
    aad[0] = dir;
    aad[1..].copy_from_slice(&seq.to_be_bytes());
    aad
}

fn decode_pub_key_b64(raw: &str) -> Result<[u8; 65], PtyCryptoError> {
    let bytes = BASE64
        .decode(raw.trim())
        .map_err(|_| PtyCryptoError::InvalidBase64)?;
    if bytes.len() != 65 || bytes[0] != 0x04 {
        return Err(PtyCryptoError::InvalidPublicKey);
    }
    let mut out = [0u8; 65];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn decode_salt_b64(raw: &str) -> Result<[u8; 32], PtyCryptoError> {
    let bytes = BASE64
        .decode(raw.trim())
        .map_err(|_| PtyCryptoError::InvalidBase64)?;
    if bytes.len() != 32 {
        return Err(PtyCryptoError::InvalidSaltLength);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}
