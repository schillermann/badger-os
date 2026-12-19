//! Open BCP-47 [`LanguageTag`] ABI value object for Badger OS internationalization.
//!
//! Pure `#![no_std]`, zero-heap, immutable value object replacing closed locale enums so
//! third-party applications can ship arbitrary languages without changing the OS ABI.

use core::fmt;

/// Maximum ASCII byte length of a canonical BCP-47 [`LanguageTag`] (e.g. `"en"`, `"de-DE"`, `"zh-Hant"`).
pub const MAX_LANGUAGE_TAG_BYTES: usize = 8;

/// Typed validation error raised when parsing a BCP-47 [`LanguageTag`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageTagFault {
    /// Input tag was empty.
    Empty,
    /// Input tag exceeded [`MAX_LANGUAGE_TAG_BYTES`] bytes.
    TooLong { len: usize, max: usize },
    /// Input did not conform to ASCII BCP-47 `language[-subtag]` syntax.
    InvalidSyntax,
}

impl fmt::Display for LanguageTagFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("language tag must not be empty"),
            Self::TooLong { len, max } => {
                write!(f, "language tag length {len} exceeds maximum {max} bytes")
            }
            Self::InvalidSyntax => f.write_str("invalid BCP-47 language tag syntax"),
        }
    }
}

/// Immutable, canonicalized BCP-47 language tag value object (e.g. `"en"`, `"de"`, `"de-DE"`).
///
/// Canonicalization rules:
/// - Primary language subtag (`2..=3` ASCII letters) is stored in lowercase (`"de"`).
/// - Optional second subtag after `'-'`:
///   - `2` ASCII letters (ISO-3166 region) stored in UPPERCASE (`"de-DE"`).
///   - `4` ASCII letters (ISO-15924 script) stored in Titlecase (`"zh-Hant"`).
///   - `3` ASCII digits (UN M.49 region) stored verbatim (`"es-419"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LanguageTag {
    bytes: [u8; MAX_LANGUAGE_TAG_BYTES],
    len: u8,
}

impl LanguageTag {
    /// Canonical English base tag (`"en"`).
    pub const EN: Self = Self::from_canonical_bytes(b"en");
    /// Canonical German base tag (`"de"`).
    pub const DE: Self = Self::from_canonical_bytes(b"de");
    /// Canonical US English regional tag (`"en-US"`).
    pub const EN_US: Self = Self::from_canonical_bytes(b"en-US");
    /// Canonical German (Germany) regional tag (`"de-DE"`).
    pub const DE_DE: Self = Self::from_canonical_bytes(b"de-DE");
    /// Canonical French base tag (`"fr"`).
    pub const FR: Self = Self::from_canonical_bytes(b"fr");
    /// Canonical French (France) regional tag (`"fr-FR"`).
    pub const FR_FR: Self = Self::from_canonical_bytes(b"fr-FR");
    /// Canonical Japanese (Japan) regional tag (`"ja-JP"`).
    pub const JA_JP: Self = Self::from_canonical_bytes(b"ja-JP");

    /// Code-free primary constructor from pre-validated canonical storage.
    const fn from_parts(bytes: [u8; MAX_LANGUAGE_TAG_BYTES], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Compile-time helper constructing one of the known canonical ASCII constants.
    const fn from_canonical_bytes(src: &[u8]) -> Self {
        let mut bytes = [0u8; MAX_LANGUAGE_TAG_BYTES];
        let mut i = 0;
        while i < src.len() && i < MAX_LANGUAGE_TAG_BYTES {
            bytes[i] = src[i];
            i += 1;
        }
        Self::from_parts(bytes, i as u8)
    }

    /// Secondary constructor validating and canonicalizing a BCP-47 string slice.
    pub const fn parse(raw: &str) -> Result<Self, LanguageTagFault> {
        let src = raw.as_bytes();
        if src.is_empty() {
            return Err(LanguageTagFault::Empty);
        }
        if src.len() > MAX_LANGUAGE_TAG_BYTES {
            return Err(LanguageTagFault::TooLong {
                len: src.len(),
                max: MAX_LANGUAGE_TAG_BYTES,
            });
        }

        let mut dash: Option<usize> = None;
        let mut i = 0;
        while i < src.len() {
            let b = src[i];
            if b == b'-' {
                if dash.is_some() {
                    return Err(LanguageTagFault::InvalidSyntax);
                }
                dash = Some(i);
            } else if !b.is_ascii_alphanumeric() {
                return Err(LanguageTagFault::InvalidSyntax);
            }
            i += 1;
        }

        let primary_end = match dash {
            Some(pos) => pos,
            None => src.len(),
        };
        if primary_end < 2 || primary_end > 3 {
            return Err(LanguageTagFault::InvalidSyntax);
        }

        let mut out = [0u8; MAX_LANGUAGE_TAG_BYTES];
        let mut p = 0;
        while p < primary_end {
            let b = src[p];
            if !b.is_ascii_alphabetic() {
                return Err(LanguageTagFault::InvalidSyntax);
            }
            out[p] = b.to_ascii_lowercase();
            p += 1;
        }

        if let Some(pos) = dash {
            out[pos] = b'-';
            let sub_start = pos + 1;
            let sub_len = src.len() - sub_start;
            match sub_len {
                2 => {
                    let b0 = src[sub_start];
                    let b1 = src[sub_start + 1];
                    if !b0.is_ascii_alphabetic() || !b1.is_ascii_alphabetic() {
                        return Err(LanguageTagFault::InvalidSyntax);
                    }
                    out[sub_start] = b0.to_ascii_uppercase();
                    out[sub_start + 1] = b1.to_ascii_uppercase();
                }
                3 => {
                    let mut k = 0;
                    while k < 3 {
                        let b = src[sub_start + k];
                        if !b.is_ascii_digit() {
                            return Err(LanguageTagFault::InvalidSyntax);
                        }
                        out[sub_start + k] = b;
                        k += 1;
                    }
                }
                4 => {
                    let mut k = 0;
                    while k < 4 {
                        let b = src[sub_start + k];
                        if !b.is_ascii_alphabetic() {
                            return Err(LanguageTagFault::InvalidSyntax);
                        }
                        out[sub_start + k] = if k == 0 {
                            b.to_ascii_uppercase()
                        } else {
                            b.to_ascii_lowercase()
                        };
                        k += 1;
                    }
                }
                _ => return Err(LanguageTagFault::InvalidSyntax),
            }
        }

        Ok(Self::from_parts(out, src.len() as u8))
    }

    /// Decodes a fixed-width zero-padded binary wire representation (`[u8; 8]` + length byte).
    pub const fn from_wire(
        bytes: [u8; MAX_LANGUAGE_TAG_BYTES],
        len: u8,
    ) -> Result<Self, LanguageTagFault> {
        let n = len as usize;
        if n == 0 {
            return Err(LanguageTagFault::Empty);
        }
        if n > MAX_LANGUAGE_TAG_BYTES {
            return Err(LanguageTagFault::TooLong {
                len: n,
                max: MAX_LANGUAGE_TAG_BYTES,
            });
        }
        let mut i = n;
        while i < MAX_LANGUAGE_TAG_BYTES {
            if bytes[i] != 0 {
                return Err(LanguageTagFault::InvalidSyntax);
            }
            i += 1;
        }
        let mut slice_ok = true;
        let mut j = 0;
        while j < n {
            if !bytes[j].is_ascii() {
                slice_ok = false;
            }
            j += 1;
        }
        if !slice_ok {
            return Err(LanguageTagFault::InvalidSyntax);
        }
        let Ok(text) = core::str::from_utf8(bytes.split_at(n).0) else {
            return Err(LanguageTagFault::InvalidSyntax);
        };
        Self::parse(text)
    }

    /// Canonical BCP-47 string slice (e.g. `"en"`, `"de-DE"`).
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("en")
    }

    /// Fixed-width canonical byte buffer and valid length for binary wire codecs.
    #[must_use]
    pub const fn to_wire(self) -> ([u8; MAX_LANGUAGE_TAG_BYTES], u8) {
        (self.bytes, self.len)
    }

    /// Primary language subtag before any `'-'` separator (`"de-DE"` → `"de"`).
    #[must_use]
    pub fn base_language(&self) -> &str {
        let len = self.base_len();
        core::str::from_utf8(&self.bytes[..len]).unwrap_or("en")
    }

    /// Returns a new [`LanguageTag`] stripped to its primary language subtag (`"de-DE"` → `"de"`).
    #[must_use]
    pub const fn base_tag(self) -> Self {
        let len = self.base_len();
        let mut out = [0u8; MAX_LANGUAGE_TAG_BYTES];
        let mut i = 0;
        while i < len {
            out[i] = self.bytes[i];
            i += 1;
        }
        Self::from_parts(out, len as u8)
    }

    /// Exact canonical match (`"de-DE"` matches only `"de-DE"`).
    #[must_use]
    pub const fn matches(self, other: Self) -> bool {
        if self.len != other.len {
            return false;
        }
        let mut i = 0;
        while i < self.len as usize {
            if self.bytes[i] != other.bytes[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Primary-language match ignoring regional/script subtags (`"de-DE"` matches `"de"` and `"de-AT"`).
    #[must_use]
    pub const fn matches_base(self, other: Self) -> bool {
        let a_len = self.base_len();
        let b_len = other.base_len();
        if a_len != b_len {
            return false;
        }
        let mut i = 0;
        while i < a_len {
            if self.bytes[i] != other.bytes[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Deterministic fallback chain:
    /// 1. Exact tag match in `available` (e.g. `"de-DE"` → `"de-DE"`),
    /// 2. Base-language exact tag in `available` (e.g. `"de-DE"` → `"de"`),
    /// 3. Any matching base-language variant in `available` (e.g. `"de"` → `"de-DE"`),
    /// 4. Caller-supplied `default` (e.g. `"fr"` → `"en"`).
    #[must_use]
    pub const fn resolve_fallback(self, available: &[Self], default: Self) -> Self {
        let mut i = 0;
        while i < available.len() {
            if available[i].matches(self) {
                return available[i];
            }
            i += 1;
        }
        let base = self.base_tag();
        let mut j = 0;
        while j < available.len() {
            if available[j].matches(base) {
                return available[j];
            }
            j += 1;
        }
        let mut k = 0;
        while k < available.len() {
            if available[k].matches_base(self) {
                return available[k];
            }
            k += 1;
        }
        default
    }

    const fn base_len(self) -> usize {
        let mut i = 0;
        let len = self.len as usize;
        while i < len {
            if self.bytes[i] == b'-' {
                return i;
            }
            i += 1;
        }
        len
    }
}

impl Default for LanguageTag {
    fn default() -> Self {
        Self::EN
    }
}

impl fmt::Display for LanguageTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Small polymorphic contract resolving a localized value `T` for an open BCP-47 [`LanguageTag`]
/// without closed locale enums or scattered `match locale` branches.
pub trait Localized<T> {
    /// Returns the value matching `language` exactly (e.g. `"de-DE"` → `"de-DE"`).
    fn exact(&self, language: LanguageTag) -> Option<T>;

    /// Returns the value matching `language`'s primary subtag (e.g. `"de-DE"` → `"de"`).
    fn base(&self, language: LanguageTag) -> Option<T>;
}

/// Base [`Localized<T>`] binding a single `(LanguageTag, T)` entry (exact & primary-subtag match).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageEntry<T> {
    tag: LanguageTag,
    value: T,
}

impl<T> LanguageEntry<T> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(tag: LanguageTag, value: T) -> Self {
        Self { tag, value }
    }
}

impl<T: Copy> Localized<T> for LanguageEntry<T> {
    fn exact(&self, language: LanguageTag) -> Option<T> {
        self.tag.matches(language).then_some(self.value)
    }

    fn base(&self, language: LanguageTag) -> Option<T> {
        self.tag.matches_base(language).then_some(self.value)
    }
}

/// [`Localized<T>`] decorator chaining `primary` ahead of `fallback` so arbitrary languages
/// compose open-closed without modifying existing types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FallbackLocalized<P, F> {
    primary: P,
    fallback: F,
}

impl<P, F> FallbackLocalized<P, F> {
    /// Code-free primary constructor decorating `fallback` with `primary`.
    #[must_use]
    pub const fn new(primary: P, fallback: F) -> Self {
        Self { primary, fallback }
    }
}

impl<T, P: Localized<T>, F: Localized<T>> Localized<T> for FallbackLocalized<P, F> {
    fn exact(&self, language: LanguageTag) -> Option<T> {
        self.primary
            .exact(language)
            .or_else(|| self.fallback.exact(language))
    }

    fn base(&self, language: LanguageTag) -> Option<T> {
        self.primary
            .base(language)
            .or_else(|| self.fallback.base(language))
    }
}

/// Terminal [`Localized<T>`] decorator guaranteeing a deterministic fallback chain:
/// `exact(tag) → base(tag) → default`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultLocalized<L, T> {
    origin: L,
    default: T,
}

impl<L, T> DefaultLocalized<L, T> {
    /// Code-free primary constructor wrapping `origin` with fallback `default`.
    #[must_use]
    pub const fn new(origin: L, default: T) -> Self {
        Self { origin, default }
    }
}

impl<T: Copy, L: Localized<T>> DefaultLocalized<L, T> {
    /// Resolves `language` deterministically to a concrete `T`:
    /// `exact(tag) → exact(base_tag) → any base match → default`.
    #[must_use]
    pub fn resolve(&self, language: LanguageTag) -> T {
        self.origin
            .exact(language)
            .or_else(|| self.origin.exact(language.base_tag()))
            .or_else(|| self.origin.base(language))
            .unwrap_or(self.default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_canonicalizes_valid_bcp47_tags() {
        assert_eq!(LanguageTag::parse("EN"), Ok(LanguageTag::EN));
        assert_eq!(LanguageTag::parse("de-de"), Ok(LanguageTag::DE_DE));
        assert_eq!(LanguageTag::parse("de-DE").unwrap().as_str(), "de-DE");
        assert_eq!(LanguageTag::parse("de-DE").unwrap().base_language(), "de");
        assert_eq!(LanguageTag::parse("zh-hant").unwrap().as_str(), "zh-Hant");
        assert_eq!(LanguageTag::parse("es-419").unwrap().as_str(), "es-419");
        assert_eq!(LanguageTag::parse("gsw").unwrap().as_str(), "gsw");
    }

    #[test]
    fn rejects_malformed_or_oversized_language_tags() {
        assert_eq!(
            LanguageTag::parse(""),
            Err(LanguageTag::parse("").unwrap_err())
        );
        assert_eq!(LanguageTag::parse(""), Err(LanguageTagFault::Empty));
        assert_eq!(
            LanguageTag::parse("de-DE-extra"),
            Err(LanguageTagFault::TooLong { len: 11, max: 8 })
        );
        assert_eq!(
            LanguageTag::parse("d"),
            Err(LanguageTagFault::InvalidSyntax)
        );
        assert_eq!(
            LanguageTag::parse("de_DE"),
            Err(LanguageTagFault::InvalidSyntax)
        );
        assert_eq!(
            LanguageTag::parse("de-"),
            Err(LanguageTagFault::InvalidSyntax)
        );
        assert_eq!(
            LanguageTag::parse("12-DE"),
            Err(LanguageTagFault::InvalidSyntax)
        );
        assert_eq!(
            LanguageTag::parse("de-12"),
            Err(LanguageTagFault::InvalidSyntax)
        );
    }

    #[test]
    fn deterministic_fallback_chain_prefers_exact_then_base_then_default() {
        let supported = [LanguageTag::EN, LanguageTag::DE];
        let de_at = LanguageTag::parse("de-AT").unwrap();

        assert_eq!(
            LanguageTag::DE.resolve_fallback(&supported, LanguageTag::EN),
            LanguageTag::DE
        );
        assert_eq!(
            LanguageTag::DE_DE.resolve_fallback(&supported, LanguageTag::EN),
            LanguageTag::DE
        );
        assert_eq!(
            de_at.resolve_fallback(&supported, LanguageTag::EN),
            LanguageTag::DE
        );
        assert_eq!(
            LanguageTag::FR.resolve_fallback(&supported, LanguageTag::EN),
            LanguageTag::EN
        );

        let regional = [LanguageTag::EN_US, LanguageTag::DE_DE];
        assert_eq!(
            LanguageTag::DE_DE.resolve_fallback(&regional, LanguageTag::EN_US),
            LanguageTag::DE_DE
        );
        assert_eq!(
            LanguageTag::DE.resolve_fallback(&regional, LanguageTag::EN_US),
            LanguageTag::DE_DE
        );
    }

    #[test]
    fn wire_roundtrip_preserves_canonical_tag_and_rejects_dirty_padding() {
        let (bytes, len) = LanguageTag::DE_DE.to_wire();
        assert_eq!(LanguageTag::from_wire(bytes, len), Ok(LanguageTag::DE_DE));

        let mut dirty = bytes;
        dirty[7] = b'x';
        assert_eq!(
            LanguageTag::from_wire(dirty, len),
            Err(LanguageTagFault::InvalidSyntax)
        );
    }

    #[test]
    fn localized_decorator_chain_resolves_exact_then_base_then_default() {
        let de_at = LanguageTag::parse("de-AT").unwrap();
        let catalog = DefaultLocalized::new(
            FallbackLocalized::new(
                LanguageEntry::new(de_at, "Servus"),
                LanguageEntry::new(LanguageTag::DE, "Hallo"),
            ),
            "Hello",
        );

        assert_eq!(catalog.resolve(de_at), "Servus");
        assert_eq!(catalog.resolve(LanguageTag::DE), "Hallo");
        assert_eq!(catalog.resolve(LanguageTag::DE_DE), "Hallo");
        assert_eq!(catalog.resolve(LanguageTag::FR), "Hello");
    }
}
