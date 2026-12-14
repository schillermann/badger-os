//! Immutable exact fixed-point [`Decimal`] value object (9 fractional digits, zero IEEE-754 drift).

use core::fmt;

use crate::expr::CalcFault;

/// Fixed decimal scaling factor (`10^9`), giving 9 exact fractional digits.
pub const DECIMAL_SCALE: i128 = 1_000_000_000;

const SCALE_DIGITS: usize = 9;
const MAX_EXPONENT_ABS: i64 = 64;

/// Immutable exact fixed-point decimal number (`value = scaled / DECIMAL_SCALE`).
///
/// Using exact decimal scaling avoids binary floating-point surprises such as
/// `0.1 + 0.2 = 0.30000000000000004` while remaining pure `#![no_std]` and zero-heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal {
    scaled: i128,
}

impl Decimal {
    /// Code-free primary constructor from a pre-scaled `i128` value.
    #[must_use]
    pub const fn from_scaled(scaled: i128) -> Self {
        Self { scaled }
    }

    /// Secondary constructor for an exact integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        Self::from_scaled((value as i128) * DECIMAL_SCALE)
    }

    /// Exact zero constant.
    #[must_use]
    pub const fn zero() -> Self {
        Self::from_scaled(0)
    }

    /// Exact one constant.
    #[must_use]
    pub const fn one() -> Self {
        Self::from_scaled(DECIMAL_SCALE)
    }

    /// Underlying scaled representation (`value * DECIMAL_SCALE`).
    #[must_use]
    pub const fn scaled(self) -> i128 {
        self.scaled
    }

    /// Parses a decimal (`42`, `3.14`, `.5`), hexadecimal (`0xFF`), or binary (`0b1010`) literal.
    pub fn parse(literal: &str) -> Result<Self, CalcFault> {
        if literal.is_empty() {
            return Err(CalcFault::InvalidNumber);
        }
        if let Some(hex) = literal
            .strip_prefix("0x")
            .or_else(|| literal.strip_prefix("0X"))
        {
            return Self::parse_radix_int(hex, 16);
        }
        if let Some(bin) = literal
            .strip_prefix("0b")
            .or_else(|| literal.strip_prefix("0B"))
        {
            return Self::parse_radix_int(bin, 2);
        }
        Self::parse_decimal(literal)
    }

    fn parse_radix_int(digits: &str, radix: u32) -> Result<Self, CalcFault> {
        if digits.is_empty() {
            return Err(CalcFault::InvalidNumber);
        }
        let mut acc: i128 = 0;
        let mut saw_digit = false;
        for byte in digits.bytes() {
            if byte == b'_' {
                continue;
            }
            let Some(digit) = (byte as char).to_digit(radix) else {
                return Err(CalcFault::InvalidNumber);
            };
            saw_digit = true;
            acc = acc
                .checked_mul(i128::from(radix))
                .and_then(|v| v.checked_add(i128::from(digit)))
                .ok_or(CalcFault::Overflow)?;
        }
        if !saw_digit {
            return Err(CalcFault::InvalidNumber);
        }
        let scaled = acc.checked_mul(DECIMAL_SCALE).ok_or(CalcFault::Overflow)?;
        Ok(Self::from_scaled(scaled))
    }

    fn parse_decimal(literal: &str) -> Result<Self, CalcFault> {
        let mut int_part: i128 = 0;
        let mut frac_part: i128 = 0;
        let mut frac_digits: usize = 0;
        let mut seen_dot = false;
        let mut seen_digit = false;

        for byte in literal.bytes() {
            match byte {
                b'_' => continue,
                b'.' => {
                    if seen_dot {
                        return Err(CalcFault::InvalidNumber);
                    }
                    seen_dot = true;
                }
                b'0'..=b'9' => {
                    seen_digit = true;
                    let digit = i128::from(byte - b'0');
                    if !seen_dot {
                        int_part = int_part
                            .checked_mul(10)
                            .and_then(|v| v.checked_add(digit))
                            .ok_or(CalcFault::Overflow)?;
                    } else {
                        if frac_digits >= SCALE_DIGITS {
                            return Err(CalcFault::InvalidNumber);
                        }
                        frac_part = frac_part * 10 + digit;
                        frac_digits += 1;
                    }
                }
                _ => return Err(CalcFault::InvalidNumber),
            }
        }

        if !seen_digit {
            return Err(CalcFault::InvalidNumber);
        }

        for _ in frac_digits..SCALE_DIGITS {
            frac_part *= 10;
        }

        let scaled = int_part
            .checked_mul(DECIMAL_SCALE)
            .and_then(|v| v.checked_add(frac_part))
            .ok_or(CalcFault::Overflow)?;
        Ok(Self::from_scaled(scaled))
    }

    /// Checked addition.
    pub fn checked_add(self, rhs: Self) -> Result<Self, CalcFault> {
        self.scaled
            .checked_add(rhs.scaled)
            .map(Self::from_scaled)
            .ok_or(CalcFault::Overflow)
    }

    /// Checked subtraction.
    pub fn checked_sub(self, rhs: Self) -> Result<Self, CalcFault> {
        self.scaled
            .checked_sub(rhs.scaled)
            .map(Self::from_scaled)
            .ok_or(CalcFault::Overflow)
    }

    /// Checked unary negation.
    pub fn checked_neg(self) -> Result<Self, CalcFault> {
        self.scaled
            .checked_neg()
            .map(Self::from_scaled)
            .ok_or(CalcFault::Overflow)
    }

    /// Checked multiplication with half-away-from-zero rounding at the 9th fractional digit.
    pub fn checked_mul(self, rhs: Self) -> Result<Self, CalcFault> {
        // Decompose `a = q_a * S + r_a` and `b = q_b * S + r_b` to avoid premature `i128`
        // overflow when multiplying large integers.
        let qa = self.scaled / DECIMAL_SCALE;
        let ra = self.scaled % DECIMAL_SCALE;
        let qb = rhs.scaled / DECIMAL_SCALE;
        let rb = rhs.scaled % DECIMAL_SCALE;

        let high = qa
            .checked_mul(qb)
            .and_then(|v| v.checked_mul(DECIMAL_SCALE))
            .ok_or(CalcFault::Overflow)?;
        let cross1 = qa.checked_mul(rb).ok_or(CalcFault::Overflow)?;
        let cross2 = qb.checked_mul(ra).ok_or(CalcFault::Overflow)?;
        let frac_prod = ra * rb; // |ra|, |rb| < 10^9 => |ra * rb| < 10^18, never overflows i128
        let half = if frac_prod >= 0 {
            DECIMAL_SCALE / 2
        } else {
            -(DECIMAL_SCALE / 2)
        };
        let low = (frac_prod + half) / DECIMAL_SCALE;

        high.checked_add(cross1)
            .and_then(|v| v.checked_add(cross2))
            .and_then(|v| v.checked_add(low))
            .map(Self::from_scaled)
            .ok_or(CalcFault::Overflow)
    }

    /// Checked division with half-away-from-zero rounding at the 9th fractional digit.
    pub fn checked_div(self, rhs: Self) -> Result<Self, CalcFault> {
        if rhs.scaled == 0 {
            return Err(CalcFault::DivisionByZero);
        }
        // Compute `(self.scaled * DECIMAL_SCALE) / rhs.scaled` using quotient + remainder
        // splitting so large numerators do not overflow `i128`.
        let q = self.scaled / rhs.scaled;
        let r = self.scaled % rhs.scaled;

        let int_scaled = q.checked_mul(DECIMAL_SCALE).ok_or(CalcFault::Overflow)?;
        let rem_scaled = r
            .checked_mul(DECIMAL_SCALE)
            .ok_or(CalcFault::Overflow)?;
        let mut frac_q = rem_scaled / rhs.scaled;
        let frac_r = rem_scaled % rhs.scaled;
        if let Some(double_r) = frac_r.checked_abs().and_then(|v| v.checked_mul(2)) {
            if let Some(abs_d) = rhs.scaled.checked_abs() {
                if double_r >= abs_d {
                    let sign = if (self.scaled < 0) ^ (rhs.scaled < 0) {
                        -1
                    } else {
                        1
                    };
                    frac_q = frac_q.checked_add(sign).ok_or(CalcFault::Overflow)?;
                }
            }
        }
        int_scaled
            .checked_add(frac_q)
            .map(Self::from_scaled)
            .ok_or(CalcFault::Overflow)
    }

    /// Checked remainder (`self % rhs`).
    pub fn checked_rem(self, rhs: Self) -> Result<Self, CalcFault> {
        if rhs.scaled == 0 {
            return Err(CalcFault::DivisionByZero);
        }
        self.scaled
            .checked_rem(rhs.scaled)
            .map(Self::from_scaled)
            .ok_or(CalcFault::Overflow)
    }

    /// Checked integer exponentiation (`self ^ exp`) via exponentiation by squaring.
    pub fn checked_pow(self, exp: Self) -> Result<Self, CalcFault> {
        if exp.scaled % DECIMAL_SCALE != 0 {
            return Err(CalcFault::NonIntegerExponent);
        }
        let n_i128 = exp.scaled / DECIMAL_SCALE;
        let n = i64::try_from(n_i128).map_err(|_| CalcFault::Overflow)?;
        if n.abs() > MAX_EXPONENT_ABS {
            return Err(CalcFault::Overflow);
        }
        if n == 0 {
            return Ok(Self::one());
        }
        let negative = n < 0;
        let mut power = n.unsigned_abs();
        let mut base = self;
        let mut acc = Self::one();

        while power > 0 {
            if power & 1 == 1 {
                acc = acc.checked_mul(base)?;
            }
            power >>= 1;
            if power > 0 {
                base = base.checked_mul(base)?;
            }
        }

        if negative {
            Self::one().checked_div(acc)
        } else {
            Ok(acc)
        }
    }

    /// Formats this decimal into a caller-provided stack buffer with trailing fractional zeros
    /// stripped (returns `None` if `buf` is too small).
    #[must_use]
    pub fn format_into(self, buf: &mut [u8]) -> Option<&str> {
        let mut writer = BufWriter::new(buf);
        if fmt::write(&mut writer, format_args!("{self}")).is_err() {
            return None;
        }
        let len = writer.len();
        core::str::from_utf8(&buf[..len]).ok()
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.scaled == 0 {
            return f.write_str("0");
        }
        let negative = self.scaled < 0;
        let mag = self.scaled.unsigned_abs();
        let scale = DECIMAL_SCALE as u128;
        let whole = mag / scale;
        let mut frac = mag % scale;

        if negative {
            f.write_str("-")?;
        }
        write!(f, "{whole}")?;
        if frac == 0 {
            return Ok(());
        }

        let mut digits = [b'0'; SCALE_DIGITS];
        for slot in digits.iter_mut().rev() {
            *slot = b'0' + (frac % 10) as u8;
            frac /= 10;
        }
        let mut end = SCALE_DIGITS;
        while end > 0 && digits[end - 1] == b'0' {
            end -= 1;
        }
        f.write_str(".")?;
        let text = core::str::from_utf8(&digits[..end]).map_err(|_| fmt::Error)?;
        f.write_str(text)
    }
}

/// Minimal zero-heap `core::fmt::Write` adapter over a fixed byte slice.
struct BufWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> BufWriter<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    const fn len(&self) -> usize {
        self.pos
    }
}

impl fmt::Write for BufWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let next = self.pos.checked_add(bytes.len()).ok_or(fmt::Error)?;
        if next > self.buf.len() {
            return Err(fmt::Error);
        }
        self.buf[self.pos..next].copy_from_slice(bytes);
        self.pos = next;
        Ok(())
    }
}
