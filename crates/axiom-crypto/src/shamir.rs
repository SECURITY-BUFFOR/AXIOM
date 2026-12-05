//! Shamir secret sharing over GF(2^8).
//!
//! Every byte of the secret is the constant term of its own random polynomial of degree
//! `threshold - 1`; share `i` holds the polynomial values at `x = i` (1-based). Any `threshold`
//! shares recover the secret by Lagrange interpolation at `x = 0`; fewer reveal nothing.
//!
//! Share encoding: `[x, y_0, y_1, …]`.

use rand::RngCore;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShamirError {
    #[error("threshold must be between 1 and the number of shares (max 255)")]
    InvalidParameters,
    #[error("not enough valid shares")]
    NotEnoughShares,
    #[error("shares are inconsistent")]
    InconsistentShares,
}

/// Multiplication in GF(2^8) with the AES polynomial x^8 + x^4 + x^3 + x + 1.
fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        let carry = a & 0x80;
        a <<= 1;
        if carry != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    p
}

/// Multiplicative inverse (a^254), `a != 0`.
fn inv(a: u8) -> u8 {
    let mut result = 1u8;
    let mut base = a;
    let mut e = 254u8;
    while e > 0 {
        if e & 1 == 1 {
            result = mul(result, base);
        }
        base = mul(base, base);
        e >>= 1;
    }
    result
}

/// Split `secret` into `shares` parts of which any `threshold` recover it.
pub fn split(secret: &[u8], threshold: usize, shares: usize) -> Result<Vec<Vec<u8>>, ShamirError> {
    if threshold == 0 || threshold > shares || shares > 255 {
        return Err(ShamirError::InvalidParameters);
    }
    let mut rng = rand::thread_rng();
    let mut out: Vec<Vec<u8>> = (1..=shares).map(|x| vec![x as u8]).collect();
    let mut coeffs = vec![0u8; threshold];
    for &byte in secret {
        coeffs[0] = byte;
        rng.fill_bytes(&mut coeffs[1..]);
        for share in out.iter_mut() {
            let x = share[0];
            // Horner's rule.
            let mut y = 0u8;
            for c in coeffs.iter().rev() {
                y = mul(y, x) ^ c;
            }
            share.push(y);
        }
    }
    coeffs.iter_mut().for_each(|c| *c = 0);
    Ok(out)
}

/// Recover the secret from at least `threshold` distinct shares.
pub fn combine(shares: &[Vec<u8>]) -> Result<Vec<u8>, ShamirError> {
    let mut seen = std::collections::HashSet::new();
    let shares: Vec<&Vec<u8>> = shares
        .iter()
        .filter(|s| s.len() > 1 && s[0] != 0 && seen.insert(s[0]))
        .collect();
    if shares.is_empty() {
        return Err(ShamirError::NotEnoughShares);
    }
    let len = shares[0].len();
    if shares.iter().any(|s| s.len() != len) {
        return Err(ShamirError::InconsistentShares);
    }
    let xs: Vec<u8> = shares.iter().map(|s| s[0]).collect();
    // Lagrange basis at 0: l_j = Π_{m≠j} x_m / (x_m - x_j); subtraction is XOR in GF(2^8).
    let basis: Vec<u8> = (0..xs.len())
        .map(|j| {
            let mut num = 1u8;
            let mut den = 1u8;
            for (m, &xm) in xs.iter().enumerate() {
                if m != j {
                    num = mul(num, xm);
                    den = mul(den, xm ^ xs[j]);
                }
            }
            mul(num, inv(den))
        })
        .collect();
    Ok((1..len)
        .map(|i| {
            shares
                .iter()
                .zip(&basis)
                .fold(0u8, |acc, (s, l)| acc ^ mul(s[i], *l))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_inverse() {
        for a in 1..=255u8 {
            assert_eq!(mul(a, inv(a)), 1);
        }
    }

    #[test]
    fn any_threshold_subset_recovers() {
        let secret: Vec<u8> = (0..32).map(|i| (i * 7 + 3) as u8).collect();
        let shares = split(&secret, 3, 5).unwrap();
        assert_eq!(shares.len(), 5);
        for a in 0..5 {
            for b in a + 1..5 {
                for c in b + 1..5 {
                    let subset = vec![shares[a].clone(), shares[b].clone(), shares[c].clone()];
                    assert_eq!(combine(&subset).unwrap(), secret);
                }
            }
        }
        // Too few shares give something else (with overwhelming probability).
        assert_ne!(combine(&shares[..2]).unwrap(), secret);
    }

    #[test]
    fn edge_cases() {
        assert_eq!(split(b"x", 0, 3), Err(ShamirError::InvalidParameters));
        assert_eq!(split(b"x", 4, 3), Err(ShamirError::InvalidParameters));
        let s = split(b"secret", 1, 2).unwrap();
        assert_eq!(combine(&s[1..]).unwrap(), b"secret");
        assert!(combine(&[]).is_err());
    }
}
