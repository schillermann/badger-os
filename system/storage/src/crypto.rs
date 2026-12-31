//! Pure-Rust, `#![no_std]`, `#![forbid(unsafe_code)]` RFC 8439 ChaCha20-Poly1305 AEAD,
//! SHA-256 key derivation, immutable [`RealmKey`] / [`AeadNonce`] / [`AuthTag`] value objects,
//! [`AeadCipher`] contract, and [`RealmKeyRing`] supporting lock/unlock and irreversible
//! crypto-shredding.

use core::fmt;

use badger_store::{Sha256, HASH_LEN};

/// Byte length of a 256-bit ChaCha20-Poly1305 realm key.
pub const KEY_LEN: usize = 32;

/// Byte length of a 96-bit RFC 8439 ChaCha20-Poly1305 nonce.
pub const NONCE_LEN: usize = 12;

/// Byte length of a 128-bit Poly1305 authentication tag.
pub const TAG_LEN: usize = 16;

/// Overhead added to every sealed AEAD envelope (`NONCE_LEN + TAG_LEN = 28` bytes).
pub const ENVELOPE_OVERHEAD: usize = NONCE_LEN + TAG_LEN;

/// Typed failure raised by cryptographic and realm-key operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoFault {
    /// Poly1305 authentication tag did not match; ciphertext, nonce, or AAD was tampered with.
    AuthenticationFailed,
    /// Caller's output buffer is too small for the sealed or opened payload.
    BufferTooSmall { required: usize, provided: usize },
    /// Ciphertext is shorter than the mandatory 16-byte authentication tag.
    CiphertextTooShort,
    /// Realm key is all zeros or otherwise invalid.
    InvalidKey,
    /// Realm key is currently locked (not present in RAM); unlock with user credentials first.
    RealmLocked,
    /// Realm key was permanently crypto-shredded and can never be recovered.
    KeyShredded,
    /// Key ring reached its fixed capacity of tracked realms.
    KeyRingFull,
    /// Per-realm monotonic nonce counter reached `u64::MAX`.
    NonceExhausted,
}

impl fmt::Display for CryptoFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthenticationFailed => write!(f, "AEAD authentication tag verification failed"),
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "crypto buffer too small: need {required} bytes, got {provided}"
                )
            }
            Self::CiphertextTooShort => write!(f, "ciphertext shorter than 16-byte auth tag"),
            Self::InvalidKey => write!(f, "invalid all-zero realm key"),
            Self::RealmLocked => write!(f, "realm key is locked"),
            Self::KeyShredded => write!(f, "realm key was permanently crypto-shredded"),
            Self::KeyRingFull => write!(f, "realm key ring capacity exceeded"),
            Self::NonceExhausted => write!(f, "per-realm AEAD nonce counter exhausted"),
        }
    }
}

/// 256-bit symmetric key protecting a single user realm.
///
/// Redacts raw key bytes in [`fmt::Debug`] and supports explicit zeroization via [`Self::shred`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RealmKey {
    bytes: [u8; KEY_LEN],
}

impl RealmKey {
    /// Code-free primary constructor from validated bytes.
    const fn from_raw(bytes: [u8; KEY_LEN]) -> Self {
        Self { bytes }
    }

    /// Secondary constructor rejecting the all-zero key sentinel.
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Result<Self, CryptoFault> {
        let mut acc = 0u8;
        for b in bytes {
            acc |= b;
        }
        if acc == 0 {
            return Err(CryptoFault::InvalidKey);
        }
        Ok(Self::from_raw(bytes))
    }

    /// Derives a 256-bit realm key from a user passphrase and per-realm salt using iterated
    /// domain-separated SHA-256 stretching (`rounds >= 1`).
    pub fn derive_from_passphrase(
        passphrase: &[u8],
        salt: &[u8],
        rounds: u32,
    ) -> Result<Self, CryptoFault> {
        if passphrase.is_empty() || salt.is_empty() || rounds == 0 {
            return Err(CryptoFault::InvalidKey);
        }
        let mut state = [0u8; HASH_LEN];
        let mut init = Sha256::new();
        init.update(b"badger-os/realm-kdf-v1");
        init.update(&(passphrase.len() as u32).to_le_bytes());
        init.update(passphrase);
        init.update(&(salt.len() as u32).to_le_bytes());
        init.update(salt);
        state.copy_from_slice(init.finalize().as_bytes());

        for round in 1..rounds {
            let mut h = Sha256::new();
            h.update(&state);
            h.update(&round.to_le_bytes());
            h.update(salt);
            state.copy_from_slice(h.finalize().as_bytes());
        }
        Self::from_bytes(state)
    }

    /// Returns the raw 32-byte key slice.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.bytes
    }

    /// Overwrites key bytes in place with zeros under `#![forbid(unsafe_code)]`; paired with
    /// [`RealmKeyRing::shred`] which drops the key slot and transitions the realm permanently to
    /// [`RealmKeyState::Shredded`].
    pub fn shred(&mut self) {
        self.bytes.fill(0);
    }
}

impl fmt::Debug for RealmKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RealmKey([REDACTED])")
    }
}

/// 96-bit RFC 8439 ChaCha20-Poly1305 nonce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AeadNonce {
    bytes: [u8; NONCE_LEN],
}

impl AeadNonce {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; NONCE_LEN]) -> Self {
        Self { bytes }
    }

    /// Secondary constructor binding a 32-bit realm prefix and 64-bit monotonic counter.
    #[must_use]
    pub const fn from_realm_counter(realm_prefix: u32, counter: u64) -> Self {
        let r = realm_prefix.to_le_bytes();
        let c = counter.to_le_bytes();
        Self::from_bytes([
            r[0], r[1], r[2], r[3], c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7],
        ])
    }

    /// Returns the 12-byte nonce array.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; NONCE_LEN] {
        &self.bytes
    }
}

/// 128-bit Poly1305 authentication tag with constant-time equality verification.
#[derive(Clone, Copy, Debug)]
pub struct AuthTag {
    bytes: [u8; TAG_LEN],
}

impl AuthTag {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; TAG_LEN]) -> Self {
        Self { bytes }
    }

    /// Returns the 16-byte tag array.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; TAG_LEN] {
        &self.bytes
    }

    /// Constant-time comparison preventing timing side-channels on MAC verification.
    #[must_use]
    pub fn ct_eq(&self, other: &Self) -> bool {
        let mut diff = 0u8;
        let mut i = 0;
        while i < TAG_LEN {
            diff |= self.bytes[i] ^ other.bytes[i];
            i += 1;
        }
        diff == 0
    }
}

impl PartialEq for AuthTag {
    fn eq(&self, other: &Self) -> bool {
        self.ct_eq(other)
    }
}

impl Eq for AuthTag {}

/// Hardware-blind Authenticated Encryption with Associated Data (AEAD) contract.
pub trait AeadCipher {
    /// Encrypts `plaintext` with `aad` and writes `ciphertext || tag` into `out`.
    fn seal(
        &self,
        key: &RealmKey,
        nonce: AeadNonce,
        aad: &[u8],
        plaintext: &[u8],
        out: &mut [u8],
    ) -> Result<usize, CryptoFault>;

    /// Verifies and decrypts `ciphertext || tag` with `aad` into `out`.
    fn open(
        &self,
        key: &RealmKey,
        nonce: AeadNonce,
        aad: &[u8],
        ciphertext_and_tag: &[u8],
        out: &mut [u8],
    ) -> Result<usize, CryptoFault>;
}

/// Pure-Rust RFC 8439 ChaCha20-Poly1305 AEAD implementation (`#![no_std]`, `#![forbid(unsafe_code)]`).
#[derive(Clone, Copy, Debug, Default)]
pub struct ChaCha20Poly1305;

impl ChaCha20Poly1305 {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        state[a] = state[a].wrapping_add(state[b]);
        state[d] ^= state[a];
        state[d] = state[d].rotate_left(16);

        state[c] = state[c].wrapping_add(state[d]);
        state[b] ^= state[c];
        state[b] = state[b].rotate_left(12);

        state[a] = state[a].wrapping_add(state[b]);
        state[d] ^= state[a];
        state[d] = state[d].rotate_left(8);

        state[c] = state[c].wrapping_add(state[d]);
        state[b] ^= state[c];
        state[b] = state[b].rotate_left(7);
    }

    fn chacha20_block(key: &[u8; KEY_LEN], counter: u32, nonce: &[u8; NONCE_LEN]) -> [u8; 64] {
        let mut initial = [0u32; 16];
        initial[0] = 0x6170_7865; // "expa"
        initial[1] = 0x3320_646e; // "nd 3"
        initial[2] = 0x7962_2d32; // "2-by"
        initial[3] = 0x6b20_6574; // "te k"
        for i in 0..8 {
            let off = i * 4;
            initial[4 + i] =
                u32::from_le_bytes([key[off], key[off + 1], key[off + 2], key[off + 3]]);
        }
        initial[12] = counter;
        initial[13] = u32::from_le_bytes([nonce[0], nonce[1], nonce[2], nonce[3]]);
        initial[14] = u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]]);
        initial[15] = u32::from_le_bytes([nonce[8], nonce[9], nonce[10], nonce[11]]);

        let mut working = initial;
        for _ in 0..10 {
            // Column rounds
            Self::quarter_round(&mut working, 0, 4, 8, 12);
            Self::quarter_round(&mut working, 1, 5, 9, 13);
            Self::quarter_round(&mut working, 2, 6, 10, 14);
            Self::quarter_round(&mut working, 3, 7, 11, 15);
            // Diagonal rounds
            Self::quarter_round(&mut working, 0, 5, 10, 15);
            Self::quarter_round(&mut working, 1, 6, 11, 12);
            Self::quarter_round(&mut working, 2, 7, 8, 13);
            Self::quarter_round(&mut working, 3, 4, 9, 14);
        }

        let mut out = [0u8; 64];
        for i in 0..16 {
            let word = working[i].wrapping_add(initial[i]).to_le_bytes();
            let off = i * 4;
            out[off..off + 4].copy_from_slice(&word);
        }
        out
    }

    fn chacha20_xor(
        key: &[u8; KEY_LEN],
        initial_counter: u32,
        nonce: &[u8; NONCE_LEN],
        input: &[u8],
        out: &mut [u8],
    ) {
        let mut counter = initial_counter;
        let mut offset = 0usize;
        while offset < input.len() {
            let keystream = Self::chacha20_block(key, counter, nonce);
            let chunk_len = core::cmp::min(64, input.len() - offset);
            for i in 0..chunk_len {
                out[offset + i] = input[offset + i] ^ keystream[i];
            }
            offset += chunk_len;
            counter = counter.wrapping_add(1);
        }
    }

    fn poly1305_key_gen(key: &[u8; KEY_LEN], nonce: &[u8; NONCE_LEN]) -> [u8; 32] {
        let block = Self::chacha20_block(key, 0, nonce);
        let mut otk = [0u8; 32];
        otk.copy_from_slice(&block[..32]);
        otk
    }

    fn compute_aead_tag(otk: &[u8; 32], aad: &[u8], ciphertext: &[u8]) -> AuthTag {
        let mut poly = Poly1305::new(otk);
        poly.update_padded16(aad);
        poly.update_padded16(ciphertext);
        let mut lengths = [0u8; 16];
        lengths[..8].copy_from_slice(&(aad.len() as u64).to_le_bytes());
        lengths[8..16].copy_from_slice(&(ciphertext.len() as u64).to_le_bytes());
        poly.update(&lengths);
        poly.finalize()
    }
}

impl AeadCipher for ChaCha20Poly1305 {
    fn seal(
        &self,
        key: &RealmKey,
        nonce: AeadNonce,
        aad: &[u8],
        plaintext: &[u8],
        out: &mut [u8],
    ) -> Result<usize, CryptoFault> {
        let required = plaintext.len().saturating_add(TAG_LEN);
        if out.len() < required {
            return Err(CryptoFault::BufferTooSmall {
                required,
                provided: out.len(),
            });
        }
        let otk = Self::poly1305_key_gen(key.as_bytes(), nonce.as_bytes());
        Self::chacha20_xor(
            key.as_bytes(),
            1,
            nonce.as_bytes(),
            plaintext,
            &mut out[..plaintext.len()],
        );
        let tag = Self::compute_aead_tag(&otk, aad, &out[..plaintext.len()]);
        out[plaintext.len()..required].copy_from_slice(tag.as_bytes());
        Ok(required)
    }

    fn open(
        &self,
        key: &RealmKey,
        nonce: AeadNonce,
        aad: &[u8],
        ciphertext_and_tag: &[u8],
        out: &mut [u8],
    ) -> Result<usize, CryptoFault> {
        if ciphertext_and_tag.len() < TAG_LEN {
            return Err(CryptoFault::CiphertextTooShort);
        }
        let ct_len = ciphertext_and_tag.len() - TAG_LEN;
        if out.len() < ct_len {
            return Err(CryptoFault::BufferTooSmall {
                required: ct_len,
                provided: out.len(),
            });
        }
        let ciphertext = &ciphertext_and_tag[..ct_len];
        let mut received_tag_bytes = [0u8; TAG_LEN];
        received_tag_bytes.copy_from_slice(&ciphertext_and_tag[ct_len..]);
        let received_tag = AuthTag::from_bytes(received_tag_bytes);

        let otk = Self::poly1305_key_gen(key.as_bytes(), nonce.as_bytes());
        let expected_tag = Self::compute_aead_tag(&otk, aad, ciphertext);
        if !expected_tag.ct_eq(&received_tag) {
            // Scrub output slice so unauthenticated bytes are never exposed
            for b in &mut out[..ct_len] {
                *b = 0;
            }
            return Err(CryptoFault::AuthenticationFailed);
        }
        Self::chacha20_xor(
            key.as_bytes(),
            1,
            nonce.as_bytes(),
            ciphertext,
            &mut out[..ct_len],
        );
        Ok(ct_len)
    }
}

/// Streaming RFC 8439 Poly1305 authenticator using constant-time 5x26-bit limb arithmetic.
struct Poly1305 {
    r: [u64; 5],
    s: [u64; 5],
    h: [u64; 5],
    pad: [u32; 4],
    buf: [u8; 16],
    buf_len: usize,
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Self {
        let t0 = u32::from_le_bytes([key[0], key[1], key[2], key[3]]);
        let t1 = u32::from_le_bytes([key[4], key[5], key[6], key[7]]);
        let t2 = u32::from_le_bytes([key[8], key[9], key[10], key[11]]);
        let t3 = u32::from_le_bytes([key[12], key[13], key[14], key[15]]);

        let r0 = u64::from(t0 & 0x03ff_ffff);
        let r1 = u64::from(((t0 >> 26) | (t1 << 6)) & 0x03ff_ff03);
        let r2 = u64::from(((t1 >> 20) | (t2 << 12)) & 0x03ff_c0ff);
        let r3 = u64::from(((t2 >> 14) | (t3 << 18)) & 0x03f0_3fff);
        let r4 = u64::from((t3 >> 8) & 0x000f_ffff);

        let pad = [
            u32::from_le_bytes([key[16], key[17], key[18], key[19]]),
            u32::from_le_bytes([key[20], key[21], key[22], key[23]]),
            u32::from_le_bytes([key[24], key[25], key[26], key[27]]),
            u32::from_le_bytes([key[28], key[29], key[30], key[31]]),
        ];

        Self {
            r: [r0, r1, r2, r3, r4],
            s: [0, r1 * 5, r2 * 5, r3 * 5, r4 * 5],
            h: [0; 5],
            pad,
            buf: [0; 16],
            buf_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        if self.buf_len > 0 {
            let need = 16 - self.buf_len;
            let take = core::cmp::min(need, data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 16 {
                let block = self.buf;
                self.process_block(&block, false);
                self.buf_len = 0;
            }
        }
        while data.len() >= 16 {
            let mut block = [0u8; 16];
            block.copy_from_slice(&data[..16]);
            self.process_block(&block, false);
            data = &data[16..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn update_padded16(&mut self, data: &[u8]) {
        self.update(data);
        let rem = data.len() % 16;
        if rem != 0 {
            let zeros = [0u8; 16];
            self.update(&zeros[..16 - rem]);
        }
    }

    fn process_block(&mut self, block: &[u8; 16], is_final_partial: bool) {
        let hibit = if is_final_partial { 0u64 } else { 1u64 << 24 };
        let t0 = u32::from_le_bytes([block[0], block[1], block[2], block[3]]);
        let t1 = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
        let t2 = u32::from_le_bytes([block[8], block[9], block[10], block[11]]);
        let t3 = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);

        self.h[0] += u64::from(t0 & 0x03ff_ffff);
        self.h[1] += u64::from(((t0 >> 26) | (t1 << 6)) & 0x03ff_ffff);
        self.h[2] += u64::from(((t1 >> 20) | (t2 << 12)) & 0x03ff_ffff);
        self.h[3] += u64::from(((t2 >> 14) | (t3 << 18)) & 0x03ff_ffff);
        self.h[4] += u64::from(t3 >> 8) | hibit;

        let [h0, h1, h2, h3, h4] = self.h;
        let [r0, r1, r2, r3, r4] = self.r;
        let [_, s1, s2, s3, s4] = self.s;

        let mut d0 = h0 * r0 + h1 * s4 + h2 * s3 + h3 * s2 + h4 * s1;
        let mut d1 = h0 * r1 + h1 * r0 + h2 * s4 + h3 * s3 + h4 * s2;
        let mut d2 = h0 * r2 + h1 * r1 + h2 * r0 + h3 * s4 + h4 * s3;
        let mut d3 = h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s4;
        let mut d4 = h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;

        let mut c = d0 >> 26;
        d0 &= 0x03ff_ffff;
        d1 += c;
        c = d1 >> 26;
        d1 &= 0x03ff_ffff;
        d2 += c;
        c = d2 >> 26;
        d2 &= 0x03ff_ffff;
        d3 += c;
        c = d3 >> 26;
        d3 &= 0x03ff_ffff;
        d4 += c;
        c = d4 >> 26;
        d4 &= 0x03ff_ffff;
        d0 += c * 5;
        c = d0 >> 26;
        d0 &= 0x03ff_ffff;
        d1 += c;

        self.h = [d0, d1, d2, d3, d4];
    }

    fn finalize(mut self) -> AuthTag {
        if self.buf_len > 0 {
            let mut block = [0u8; 16];
            block[..self.buf_len].copy_from_slice(&self.buf[..self.buf_len]);
            block[self.buf_len] = 1;
            self.process_block(&block, true);
        }

        let [mut h0, mut h1, mut h2, mut h3, mut h4] = self.h;

        let mut c = h1 >> 26;
        h1 &= 0x03ff_ffff;
        h2 += c;
        c = h2 >> 26;
        h2 &= 0x03ff_ffff;
        h3 += c;
        c = h3 >> 26;
        h3 &= 0x03ff_ffff;
        h4 += c;
        c = h4 >> 26;
        h4 &= 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;

        // Compute h + 5 - 2^130 to conditionally select reduced value in constant time
        let mut g0 = h0.wrapping_add(5);
        c = g0 >> 26;
        g0 &= 0x03ff_ffff;
        let mut g1 = h1.wrapping_add(c);
        c = g1 >> 26;
        g1 &= 0x03ff_ffff;
        let mut g2 = h2.wrapping_add(c);
        c = g2 >> 26;
        g2 &= 0x03ff_ffff;
        let mut g3 = h3.wrapping_add(c);
        c = g3 >> 26;
        g3 &= 0x03ff_ffff;
        let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

        let mask = (g4 >> 63).wrapping_sub(1);
        g0 &= mask;
        g1 &= mask;
        g2 &= mask;
        g3 &= mask;
        let g4_masked = g4 & mask;
        let nmask = !mask;
        h0 = (h0 & nmask) | g0;
        h1 = (h1 & nmask) | g1;
        h2 = (h2 & nmask) | g2;
        h3 = (h3 & nmask) | g3;
        h4 = (h4 & nmask) | g4_masked;

        // Reassemble 128-bit accumulator into 4 x 32-bit words and add pad
        let f0 = (h0 | (h1 << 26)) & 0xffff_ffff;
        let f1 = ((h1 >> 6) | (h2 << 20)) & 0xffff_ffff;
        let f2 = ((h2 >> 12) | (h3 << 14)) & 0xffff_ffff;
        let f3 = ((h3 >> 18) | (h4 << 8)) & 0xffff_ffff;

        let mut acc = f0 + u64::from(self.pad[0]);
        let out0 = acc as u32;
        acc = f1 + u64::from(self.pad[1]) + (acc >> 32);
        let out1 = acc as u32;
        acc = f2 + u64::from(self.pad[2]) + (acc >> 32);
        let out2 = acc as u32;
        acc = f3 + u64::from(self.pad[3]) + (acc >> 32);
        let out3 = acc as u32;

        let mut tag = [0u8; TAG_LEN];
        tag[0..4].copy_from_slice(&out0.to_le_bytes());
        tag[4..8].copy_from_slice(&out1.to_le_bytes());
        tag[8..12].copy_from_slice(&out2.to_le_bytes());
        tag[12..16].copy_from_slice(&out3.to_le_bytes());
        AuthTag::from_bytes(tag)
    }
}

/// Lifecycle state of a single realm's encryption key inside [`RealmKeyRing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RealmKeyState {
    /// Realm exists, but its key is locked (not loaded in RAM).
    Locked,
    /// Realm key is active in RAM and ready for AEAD seal/open.
    Unlocked,
    /// Realm key was irreversibly crypto-shredded.
    Shredded,
}

#[derive(Clone, Copy)]
struct RealmKeySlot {
    realm_id: u16,
    state: RealmKeyState,
    key: Option<RealmKey>,
    nonce_counter: u64,
}

impl RealmKeySlot {
    const fn new_locked(realm_id: u16) -> Self {
        Self {
            realm_id,
            state: RealmKeyState::Locked,
            key: None,
            nonce_counter: 1,
        }
    }
}

/// Fixed-capacity per-realm key ring enforcing key isolation, monotonic nonces, lock/unlock,
/// and irreversible crypto-shredding.
pub struct RealmKeyRing<const MAX_REALMS: usize> {
    slots: [Option<RealmKeySlot>; MAX_REALMS],
}

impl<const MAX_REALMS: usize> RealmKeyRing<MAX_REALMS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_REALMS],
        }
    }

    fn find_slot(&self, realm_id: u16) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| matches!(slot, Some(s) if s.realm_id == realm_id))
    }

    /// Registers a new realm in the [`RealmKeyState::Locked`] state (no key material yet).
    pub fn register_realm(&mut self, realm_id: u16) -> Result<(), CryptoFault> {
        if self.find_slot(realm_id).is_some() {
            return Ok(());
        }
        let empty = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(CryptoFault::KeyRingFull)?;
        self.slots[empty] = Some(RealmKeySlot::new_locked(realm_id));
        Ok(())
    }

    /// Unlocks a registered realm by loading its [`RealmKey`] into RAM.
    pub fn unlock(&mut self, realm_id: u16, key: RealmKey) -> Result<(), CryptoFault> {
        let idx = match self.find_slot(realm_id) {
            Some(i) => i,
            None => {
                self.register_realm(realm_id)?;
                self.find_slot(realm_id).ok_or(CryptoFault::KeyRingFull)?
            }
        };
        let slot = self.slots[idx].as_mut().ok_or(CryptoFault::RealmLocked)?;
        if slot.state == RealmKeyState::Shredded {
            return Err(CryptoFault::KeyShredded);
        }
        slot.key = Some(key);
        slot.state = RealmKeyState::Unlocked;
        Ok(())
    }

    /// Locks an unlocked realm, zeroizing its in-RAM key without permanently shredding it.
    pub fn lock(&mut self, realm_id: u16) -> Result<(), CryptoFault> {
        let idx = self.find_slot(realm_id).ok_or(CryptoFault::RealmLocked)?;
        let slot = self.slots[idx].as_mut().ok_or(CryptoFault::RealmLocked)?;
        if slot.state == RealmKeyState::Shredded {
            return Err(CryptoFault::KeyShredded);
        }
        if let Some(ref mut k) = slot.key {
            k.shred();
        }
        slot.key = None;
        slot.state = RealmKeyState::Locked;
        Ok(())
    }

    /// Permanently crypto-shreds a realm's key: zeroizes in-RAM key bytes and marks the realm
    /// [`RealmKeyState::Shredded`] so it can never be unlocked again.
    pub fn shred(&mut self, realm_id: u16) -> Result<(), CryptoFault> {
        let idx = self.find_slot(realm_id).ok_or(CryptoFault::RealmLocked)?;
        let slot = self.slots[idx].as_mut().ok_or(CryptoFault::RealmLocked)?;
        if let Some(ref mut k) = slot.key {
            k.shred();
        }
        slot.key = None;
        slot.state = RealmKeyState::Shredded;
        Ok(())
    }

    /// Returns the lifecycle state of `realm_id`.
    #[must_use]
    pub fn state(&self, realm_id: u16) -> Option<RealmKeyState> {
        let idx = self.find_slot(realm_id)?;
        self.slots[idx].map(|s| s.state)
    }

    /// Returns the active [`RealmKey`] if the realm is unlocked.
    pub fn active_key(&self, realm_id: u16) -> Result<&RealmKey, CryptoFault> {
        let idx = self.find_slot(realm_id).ok_or(CryptoFault::RealmLocked)?;
        let slot = self.slots[idx].as_ref().ok_or(CryptoFault::RealmLocked)?;
        match slot.state {
            RealmKeyState::Unlocked => slot.key.as_ref().ok_or(CryptoFault::RealmLocked),
            RealmKeyState::Locked => Err(CryptoFault::RealmLocked),
            RealmKeyState::Shredded => Err(CryptoFault::KeyShredded),
        }
    }

    /// Allocates a strictly monotonic, never-repeated 96-bit [`AeadNonce`] for `realm_id`
    /// combining `epoch` (e.g. persistent superblock mount generation) with an intra-session
    /// 64-bit counter so nonces never repeat across reboots.
    pub fn next_nonce_in_epoch(
        &mut self,
        realm_id: u16,
        epoch: u32,
    ) -> Result<AeadNonce, CryptoFault> {
        let idx = self.find_slot(realm_id).ok_or(CryptoFault::RealmLocked)?;
        let slot = self.slots[idx].as_mut().ok_or(CryptoFault::RealmLocked)?;
        match slot.state {
            RealmKeyState::Unlocked => {
                let counter = slot.nonce_counter;
                slot.nonce_counter = counter.checked_add(1).ok_or(CryptoFault::NonceExhausted)?;
                Ok(AeadNonce::from_realm_counter(epoch, counter))
            }
            RealmKeyState::Locked => Err(CryptoFault::RealmLocked),
            RealmKeyState::Shredded => Err(CryptoFault::KeyShredded),
        }
    }

    /// Allocates a strictly monotonic 96-bit [`AeadNonce`] using `realm_id` as the 32-bit prefix.
    pub fn next_nonce(&mut self, realm_id: u16) -> Result<AeadNonce, CryptoFault> {
        self.next_nonce_in_epoch(realm_id, u32::from(realm_id))
    }
}

impl<const MAX_REALMS: usize> Default for RealmKeyRing<MAX_REALMS> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8439_section_2_8_2_chacha20_poly1305_test_vector() {
        let key = RealmKey::from_bytes([
            0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d,
            0x8e, 0x8f, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b,
            0x9c, 0x9d, 0x9e, 0x9f,
        ])
        .unwrap();
        let nonce = AeadNonce::from_bytes([
            0x07, 0x00, 0x00, 0x00, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47,
        ]);
        let aad = [
            0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
        ];
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";

        let expected_ct = [
            0xd3, 0x1a, 0x8d, 0x34, 0x64, 0x8e, 0x60, 0xdb, 0x7b, 0x86, 0xaf, 0xbc, 0x53, 0xef,
            0x7e, 0xc2, 0xa4, 0xad, 0xed, 0x51, 0x29, 0x6e, 0x08, 0xfe, 0xa9, 0xe2, 0xb5, 0xa7,
            0x36, 0xee, 0x62, 0xd6, 0x3d, 0xbe, 0xa4, 0x5e, 0x8c, 0xa9, 0x67, 0x12, 0x82, 0xfa,
            0xfb, 0x69, 0xda, 0x92, 0x72, 0x8b, 0x1a, 0x71, 0xde, 0x0a, 0x9e, 0x06, 0x0b, 0x29,
            0x05, 0xd6, 0xa5, 0xb6, 0x7e, 0xcd, 0x3b, 0x36, 0x92, 0xdd, 0xbd, 0x7f, 0x2d, 0x77,
            0x8b, 0x8c, 0x98, 0x03, 0xae, 0xe3, 0x28, 0x09, 0x1b, 0x58, 0xfa, 0xb3, 0x24, 0xe4,
            0xfa, 0xd6, 0x75, 0x94, 0x55, 0x85, 0x80, 0x8b, 0x48, 0x31, 0xd7, 0xbc, 0x3f, 0xf4,
            0xde, 0xf0, 0x8e, 0x4b, 0x7a, 0x9d, 0xe5, 0x76, 0xd2, 0x65, 0x86, 0xce, 0xc6, 0x4b,
            0x61, 0x16,
        ];
        let expected_tag = [
            0x1a, 0xe1, 0x0b, 0x59, 0x4f, 0x09, 0xe2, 0x6a, 0x7e, 0x90, 0x2e, 0xcb, 0xd0, 0x60,
            0x06, 0x91,
        ];

        let cipher = ChaCha20Poly1305::new();
        let mut sealed = [0u8; 160];
        let n = cipher
            .seal(&key, nonce, &aad, plaintext, &mut sealed)
            .unwrap();
        assert_eq!(n, plaintext.len() + TAG_LEN);
        assert_eq!(&sealed[..plaintext.len()], &expected_ct);
        assert_eq!(&sealed[plaintext.len()..n], &expected_tag);

        let mut opened = [0u8; 160];
        let m = cipher
            .open(&key, nonce, &aad, &sealed[..n], &mut opened)
            .unwrap();
        assert_eq!(&opened[..m], plaintext);

        // Tampering with ciphertext, tag, or AAD must fail closed and scrub output
        sealed[5] ^= 0x01;
        assert_eq!(
            cipher.open(&key, nonce, &aad, &sealed[..n], &mut opened),
            Err(CryptoFault::AuthenticationFailed)
        );
        assert!(opened[..m].iter().all(|&b| b == 0));

        sealed[5] ^= 0x01;
        let mut bad_aad = aad;
        bad_aad[0] ^= 0x80;
        assert_eq!(
            cipher.open(&key, nonce, &bad_aad, &sealed[..n], &mut opened),
            Err(CryptoFault::AuthenticationFailed)
        );
    }

    #[test]
    fn key_ring_enforces_lock_unlock_monotonic_nonces_and_irreversible_shred() {
        let mut ring = RealmKeyRing::<2>::new();
        let key = RealmKey::derive_from_passphrase(b"correct-horse", b"realm-1-salt", 8).unwrap();
        ring.register_realm(1).unwrap();
        assert_eq!(ring.state(1), Some(RealmKeyState::Locked));
        assert_eq!(ring.active_key(1), Err(CryptoFault::RealmLocked));

        ring.unlock(1, key).unwrap();
        assert_eq!(ring.state(1), Some(RealmKeyState::Unlocked));
        let n1 = ring.next_nonce(1).unwrap();
        let n2 = ring.next_nonce(1).unwrap();
        assert_ne!(n1, n2);

        ring.lock(1).unwrap();
        assert_eq!(ring.active_key(1), Err(CryptoFault::RealmLocked));
        ring.unlock(1, key).unwrap();
        assert_eq!(ring.active_key(1).unwrap(), &key);

        ring.shred(1).unwrap();
        assert_eq!(ring.state(1), Some(RealmKeyState::Shredded));
        assert_eq!(ring.active_key(1), Err(CryptoFault::KeyShredded));
        assert_eq!(ring.unlock(1, key), Err(CryptoFault::KeyShredded));
    }
}
