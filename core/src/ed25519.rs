//! Ed25519 (RFC 8032) and minisign, matching the former Python helper.

use sha2::{Digest, Sha512};

const P: [u64; 4] = [
    0xffff_ffff_ffff_ffed,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_ffff_ffff,
    0x7fff_ffff_ffff_ffff,
];
const L: [u64; 4] = [
    0x5812_631a_5cf5_d3ed,
    0x14de_f9de_a2f7_9cd6,
    0x0000_0000_0000_0000,
    0x1000_0000_0000_0000,
];

#[derive(Clone, Copy)]
struct Fe([u64; 4]);

impl Fe {
    fn zero() -> Self {
        Fe([0; 4])
    }
    fn one() -> Self {
        Fe([1, 0, 0, 0])
    }
    fn from_u64(v: u64) -> Self {
        Fe([v, 0, 0, 0])
    }
    fn from_bytes(bytes: &[u8; 32]) -> Self {
        let mut limbs = [0u64; 4];
        for i in 0..4 {
            let mut chunk = [0u8; 8];
            chunk.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
            limbs[i] = u64::from_le_bytes(chunk);
        }
        let mut fe = Fe(limbs);
        fe.reduce();
        fe
    }
    fn to_bytes(self) -> [u8; 32] {
        let mut fe = self;
        fe.reduce();
        let mut out = [0u8; 32];
        for i in 0..4 {
            out[i * 8..i * 8 + 8].copy_from_slice(&fe.0[i].to_le_bytes());
        }
        out
    }
    fn is_zero(self) -> bool {
        let mut fe = self;
        fe.reduce();
        fe.0 == [0; 4]
    }
    fn bit0(self) -> u8 {
        let mut fe = self;
        fe.reduce();
        (fe.0[0] & 1) as u8
    }
    fn reduce(&mut self) {
        while cmp4(&self.0, &P) != std::cmp::Ordering::Less {
            self.0 = sub4(&self.0, &P);
        }
    }
}

fn cmp4(a: &[u64; 4], b: &[u64; 4]) -> std::cmp::Ordering {
    for i in (0..4).rev() {
        match a[i].cmp(&b[i]) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

fn add4(a: &[u64; 4], b: &[u64; 4]) -> ([u64; 4], bool) {
    let mut out = [0u64; 4];
    let mut carry = 0u128;
    for i in 0..4 {
        let sum = a[i] as u128 + b[i] as u128 + carry;
        out[i] = sum as u64;
        carry = sum >> 64;
    }
    (out, carry != 0)
}

fn sub4(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
    let mut out = [0u64; 4];
    let mut borrow = 0i128;
    for i in 0..4 {
        let diff = a[i] as i128 - b[i] as i128 - borrow;
        if diff < 0 {
            out[i] = (diff + (1i128 << 64)) as u64;
            borrow = 1;
        } else {
            out[i] = diff as u64;
            borrow = 0;
        }
    }
    out
}

fn mul4(a: &[u64; 4], b: &[u64; 4]) -> [u64; 8] {
    let mut out = [0u64; 8];
    for i in 0..4 {
        let mut carry = 0u128;
        for j in 0..4 {
            let idx = i + j;
            let prod = a[i] as u128 * b[j] as u128 + out[idx] as u128 + carry;
            out[idx] = prod as u64;
            carry = prod >> 64;
        }
        let mut k = i + 4;
        while carry != 0 && k < 8 {
            let sum = out[k] as u128 + carry;
            out[k] = sum as u64;
            carry = sum >> 64;
            k += 1;
        }
    }
    out
}

fn fe_add(a: Fe, b: Fe) -> Fe {
    let (mut sum, carry) = add4(&a.0, &b.0);
    if carry || cmp4(&sum, &P) != std::cmp::Ordering::Less {
        sum = sub4(&sum, &P);
    }
    Fe(sum)
}

fn fe_sub(a: Fe, b: Fe) -> Fe {
    if cmp4(&a.0, &b.0) == std::cmp::Ordering::Less {
        Fe(sub4(&add4(&a.0, &P).0, &b.0))
    } else {
        Fe(sub4(&a.0, &b.0))
    }
}

fn fe_mul(a: Fe, b: Fe) -> Fe {
    let prod = mul4(&a.0, &b.0);
    reduce8(&prod)
}

fn reduce8(prod: &[u64; 8]) -> Fe {
    // 2^256 ≡ 38 (mod 2^255-19)
    let mut acc = [0u128; 5];
    for i in 0..4 {
        acc[i] = prod[i] as u128;
    }
    let mut carry_hi = 0u128;
    for i in 0..4 {
        let add = (prod[i + 4] as u128) * 38 + carry_hi;
        acc[i] += add & 0xffff_ffff_ffff_ffff;
        carry_hi = add >> 64;
        if acc[i] > 0xffff_ffff_ffff_ffff {
            carry_hi += acc[i] >> 64;
            acc[i] &= 0xffff_ffff_ffff_ffff;
        }
    }
    acc[4] = carry_hi;
    while acc[4] != 0 {
        let extra = acc[4] * 38;
        acc[4] = 0;
        acc[0] += extra;
        for i in 0..4 {
            if acc[i] > 0xffff_ffff_ffff_ffff {
                acc[i + 1] += acc[i] >> 64;
                acc[i] &= 0xffff_ffff_ffff_ffff;
            }
        }
    }
    let mut limbs = [acc[0] as u64, acc[1] as u64, acc[2] as u64, acc[3] as u64];
    while cmp4(&limbs, &P) != std::cmp::Ordering::Less {
        limbs = sub4(&limbs, &P);
    }
    Fe(limbs)
}

fn fe_inv(a: Fe) -> Fe {
    fe_pow(a, &sub4(&P, &[2, 0, 0, 0]))
}

fn fe_pow(base: Fe, exp: &[u64; 4]) -> Fe {
    let mut result = Fe::one();
    let mut b = base;
    for i in 0..256 {
        if (exp[i / 64] >> (i % 64)) & 1 == 1 {
            result = fe_mul(result, b);
        }
        b = fe_mul(b, b);
    }
    result
}

fn fe_neg(a: Fe) -> Fe {
    if a.is_zero() {
        a
    } else {
        Fe(sub4(&P, &{
            let mut t = a;
            t.reduce();
            t.0
        }))
    }
}

fn d_const() -> Fe {
    // -121665 * inv(121666) mod P
    let inv = fe_inv(Fe::from_u64(121666));
    fe_neg(fe_mul(Fe::from_u64(121665), inv))
}

fn sqrt_m1() -> Fe {
    // 2^((P-1)/4) mod P
    let exp = {
        let mut e = P;
        // (P-1)/4 = 2^253 - 5
        e[0] = e[0].wrapping_sub(1);
        // shift right 2
        let mut out = [0u64; 4];
        out[0] = (e[0] >> 2) | (e[1] << 62);
        out[1] = (e[1] >> 2) | (e[2] << 62);
        out[2] = (e[2] >> 2) | (e[3] << 62);
        out[3] = e[3] >> 2;
        out
    };
    fe_pow(Fe::from_u64(2), &exp)
}

#[derive(Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

fn identity() -> Point {
    Point {
        x: Fe::zero(),
        y: Fe::one(),
        z: Fe::one(),
        t: Fe::zero(),
    }
}

fn point_add(p: Point, q: Point) -> Point {
    let d = d_const();
    let a = fe_mul(fe_sub(p.y, p.x), fe_sub(q.y, q.x));
    let b = fe_mul(fe_add(p.y, p.x), fe_add(q.y, q.x));
    let c = fe_mul(fe_mul(Fe::from_u64(2), fe_mul(p.t, q.t)), d);
    let dd = fe_mul(Fe::from_u64(2), fe_mul(p.z, q.z));
    let e = fe_sub(b, a);
    let f = fe_sub(dd, c);
    let g = fe_add(dd, c);
    let h = fe_add(b, a);
    Point {
        x: fe_mul(e, f),
        y: fe_mul(g, h),
        z: fe_mul(f, g),
        t: fe_mul(e, h),
    }
}

fn point_mul(scalar: &[u64; 4], p: Point) -> Point {
    let mut q = identity();
    let mut base = p;
    for i in 0..256 {
        if (scalar[i / 64] >> (i % 64)) & 1 == 1 {
            q = point_add(q, base);
        }
        base = point_add(base, base);
    }
    q
}

fn point_same(p: Point, q: Point) -> bool {
    fe_mul(p.x, q.z).to_bytes() == fe_mul(q.x, p.z).to_bytes()
        && fe_mul(p.y, q.z).to_bytes() == fe_mul(q.y, p.z).to_bytes()
}

fn recover_x(y: Fe, sign: u8) -> Option<Fe> {
    let y2 = fe_mul(y, y);
    let x2 = fe_mul(fe_sub(y2, Fe::one()), fe_inv(fe_add(fe_mul(d_const(), y2), Fe::one())));
    if x2.is_zero() {
        return if sign == 0 { Some(Fe::zero()) } else { None };
    }
    // x = x2^((P+3)/8)
    let exp = {
        let (sum, _) = add4(&P, &[3, 0, 0, 0]);
        let mut out = [0u64; 4];
        out[0] = (sum[0] >> 3) | (sum[1] << 61);
        out[1] = (sum[1] >> 3) | (sum[2] << 61);
        out[2] = (sum[2] >> 3) | (sum[3] << 61);
        out[3] = sum[3] >> 3;
        out
    };
    let mut x = fe_pow(x2, &exp);
    if !fe_sub(fe_mul(x, x), x2).is_zero() {
        x = fe_mul(x, sqrt_m1());
    }
    if !fe_sub(fe_mul(x, x), x2).is_zero() {
        return None;
    }
    if x.bit0() != sign {
        x = fe_neg(x);
    }
    Some(x)
}

fn base_point() -> Point {
    let gy = fe_mul(Fe::from_u64(4), fe_inv(Fe::from_u64(5)));
    let gx = recover_x(gy, 0).expect("base point");
    Point {
        x: gx,
        y: gy,
        z: Fe::one(),
        t: fe_mul(gx, gy),
    }
}

fn compress(p: Point) -> [u8; 32] {
    let zi = fe_inv(p.z);
    let x = fe_mul(p.x, zi);
    let y = fe_mul(p.y, zi);
    let mut out = y.to_bytes();
    out[31] |= x.bit0() << 7;
    out
}

fn decompress(s: &[u8]) -> Option<Point> {
    if s.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(s);
    let sign = bytes[31] >> 7;
    bytes[31] &= 0x7f;
    let y = Fe::from_bytes(&bytes);
    // y must be < P; from_bytes already reduced, but values with high bit cleared
    // that were >= P after clearing are invalid if original y encoding >= P.
    let mut raw = [0u64; 4];
    for i in 0..4 {
        let mut chunk = [0u8; 8];
        chunk.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
        raw[i] = u64::from_le_bytes(chunk);
    }
    if cmp4(&raw, &P) != std::cmp::Ordering::Less {
        return None;
    }
    let x = recover_x(y, sign)?;
    Some(Point {
        x,
        y,
        z: Fe::one(),
        t: fe_mul(x, y),
    })
}

fn sha512_int(parts: &[&[u8]]) -> [u8; 64] {
    let mut hasher = Sha512::new();
    for part in parts {
        hasher.update(part);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 64];
    out.copy_from_slice(&digest);
    out
}

fn sc_from_bytes_wide(bytes: &[u8; 64]) -> [u64; 4] {
    // Reduce 512-bit little-endian integer mod L.
    let mut n = [0u64; 8];
    for i in 0..8 {
        let mut chunk = [0u8; 8];
        chunk.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
        n[i] = u64::from_le_bytes(chunk);
    }
    sc_reduce8(&n)
}

fn sc_from_bytes32(bytes: &[u8; 32]) -> [u64; 4] {
    let mut n = [0u64; 4];
    for i in 0..4 {
        let mut chunk = [0u8; 8];
        chunk.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
        n[i] = u64::from_le_bytes(chunk);
    }
    n
}

fn sc_reduce8(n: &[u64; 8]) -> [u64; 4] {
    // Barrett-less: repeated subtract of L shifted. Simple bit algorithm.
    let mut rem = [0u64; 5];
    for bit in (0..512).rev() {
        // rem <<= 1
        let mut carry = 0u64;
        for limb in rem.iter_mut() {
            let next = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next;
        }
        rem[0] |= (n[bit / 64] >> (bit % 64)) & 1;
        while ge5(&rem, &L) {
            sub5_l(&mut rem);
        }
    }
    [rem[0], rem[1], rem[2], rem[3]]
}

fn ge5(rem: &[u64; 5], l: &[u64; 4]) -> bool {
    if rem[4] != 0 {
        return true;
    }
    cmp4(&[rem[0], rem[1], rem[2], rem[3]], l) != std::cmp::Ordering::Less
}

fn sub5_l(rem: &mut [u64; 5]) {
    let mut borrow = 0i128;
    for i in 0..4 {
        let diff = rem[i] as i128 - L[i] as i128 - borrow;
        if diff < 0 {
            rem[i] = (diff + (1i128 << 64)) as u64;
            borrow = 1;
        } else {
            rem[i] = diff as u64;
            borrow = 0;
        }
    }
    rem[4] = (rem[4] as i128 - borrow) as u64;
}

fn sc_mul_add(a: &[u64; 4], b: &[u64; 4], c: &[u64; 4]) -> [u64; 4] {
    // (a + b * c) mod L  where a is already reduced? a may be r which is reduced.
    let prod = mul4(b, c);
    let mut wide = [0u64; 8];
    wide[..4].copy_from_slice(a);
    let (sum, carry) = add8(&wide, &prod);
    let mut with_carry = sum;
    if carry {
        // extremely unlikely for these sizes; fold
        with_carry[0] = with_carry[0].wrapping_add(0); // keep
    }
    sc_reduce8(&with_carry)
}

fn add8(a: &[u64; 8], b: &[u64; 8]) -> ([u64; 8], bool) {
    let mut out = [0u64; 8];
    let mut carry = 0u128;
    for i in 0..8 {
        let sum = a[i] as u128 + b[i] as u128 + carry;
        out[i] = sum as u64;
        carry = sum >> 64;
    }
    (out, carry != 0)
}

fn sc_to_bytes(s: &[u64; 4]) -> [u8; 32] {
    let mut out = [0u8; 32];
    for i in 0..4 {
        out[i * 8..i * 8 + 8].copy_from_slice(&s[i].to_le_bytes());
    }
    out
}

fn expand(seed: &[u8; 32]) -> ([u64; 4], [u8; 32]) {
    let digest = sha512_int(&[seed]);
    let mut a_bytes = [0u8; 32];
    a_bytes.copy_from_slice(&digest[..32]);
    a_bytes[0] &= 248;
    a_bytes[31] &= 127;
    a_bytes[31] |= 64;
    let mut prefix = [0u8; 32];
    prefix.copy_from_slice(&digest[32..]);
    (sc_from_bytes32(&a_bytes), prefix)
}

pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    let (a, _) = expand(seed);
    compress(point_mul(&a, base_point()))
}

pub fn sign(seed: &[u8; 32], message: &[u8]) -> [u8; 64] {
    let (a, prefix) = expand(seed);
    let public = compress(point_mul(&a, base_point()));
    let r = sc_from_bytes_wide(&sha512_int(&[&prefix, message]));
    let rs = compress(point_mul(&r, base_point()));
    let k = sc_from_bytes_wide(&sha512_int(&[&rs, &public, message]));
    let s = sc_mul_add(&r, &k, &a);
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&rs);
    out[32..].copy_from_slice(&sc_to_bytes(&s));
    out
}

pub fn verify(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    if public.len() != 32 || signature.len() != 64 {
        return false;
    }
    let Some(a) = decompress(public) else {
        return false;
    };
    let Some(r) = decompress(&signature[..32]) else {
        return false;
    };
    let mut s_bytes = [0u8; 32];
    s_bytes.copy_from_slice(&signature[32..]);
    let s = sc_from_bytes32(&s_bytes);
    if cmp4(&s, &L) != std::cmp::Ordering::Less {
        return false;
    }
    let k = sc_from_bytes_wide(&sha512_int(&[&signature[..32], public, message]));
    point_same(point_mul(&s, base_point()), point_add(r, point_mul(&k, a)))
}

pub fn blake2b_512(message: &[u8]) -> [u8; 64] {
    blake2b(message, 64)
}

fn blake2b(message: &[u8], out_len: usize) -> [u8; 64] {
    const IV: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    const SIGMA: [[usize; 16]; 12] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
        [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
        [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
        [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
        [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    ];
    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }
    fn compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
        let mut m = [0u64; 16];
        for i in 0..16 {
            let mut chunk = [0u8; 8];
            chunk.copy_from_slice(&block[i * 8..i * 8 + 8]);
            m[i] = u64::from_le_bytes(chunk);
        }
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= t as u64;
        v[13] ^= (t >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for round in 0..12 {
            let s = SIGMA[round];
            g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            h[i] ^= v[i] ^ v[i + 8];
        }
    }

    let mut h = IV;
    h[0] ^= 0x0101_0000 ^ (out_len as u64);
    let mut offset = 0;
    let mut t = 0u128;
    while message.len() - offset > 128 {
        let mut block = [0u8; 128];
        block.copy_from_slice(&message[offset..offset + 128]);
        t += 128;
        compress(&mut h, &block, t, false);
        offset += 128;
    }
    let mut block = [0u8; 128];
    let rest = message.len() - offset;
    block[..rest].copy_from_slice(&message[offset..]);
    t += rest as u128;
    compress(&mut h, &block, t, true);
    let mut out = [0u8; 64];
    for i in 0..8 {
        out[i * 8..i * 8 + 8].copy_from_slice(&h[i].to_le_bytes());
    }
    out
}

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i];
        let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
        out.push(B64[(b0 >> 2) as usize] as char);
        out.push(B64[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < data.len() {
            out.push(B64[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < data.len() {
            out.push(B64[(b2 & 63) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

pub fn b64decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let pad = bytes[i + 2] == b'=' || bytes[i + 3] == b'=';
        if pad && i + 4 != bytes.len() {
            return None;
        }
        let a = val(bytes[i])?;
        let b = val(bytes[i + 1])?;
        out.push((a << 2) | (b >> 4));
        if bytes[i + 2] == b'=' {
            if bytes[i + 3] != b'=' || (b & 0x0f) != 0 {
                return None;
            }
        } else {
            let c = val(bytes[i + 2])?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if bytes[i + 3] == b'=' {
                if (c & 0x03) != 0 {
                    return None;
                }
            } else {
                let d = val(bytes[i + 3])?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

pub struct ParsedSignature {
    pub alg: [u8; 2],
    pub key_id: [u8; 8],
    pub sig: [u8; 64],
    pub trusted: Vec<u8>,
    pub global_sig: [u8; 64],
}

pub fn parse_public_key(text: &str) -> Result<([u8; 8], [u8; 32]), String> {
    let lines: Vec<&str> = text
        .trim()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let lines = if lines.first().is_some_and(|line| line.starts_with("untrusted comment:")) {
        &lines[1..]
    } else {
        &lines[..]
    };
    if lines.len() != 1 {
        return Err("public key: expected one base64 line".into());
    }
    let Some(raw) = b64decode(lines[0]) else {
        return Err("public key: not base64".into());
    };
    if raw.len() != 42 || &raw[..2] != b"Ed" {
        return Err("public key: not a minisign Ed25519 key".into());
    }
    let mut key_id = [0u8; 8];
    let mut public = [0u8; 32];
    key_id.copy_from_slice(&raw[2..10]);
    public.copy_from_slice(&raw[10..]);
    Ok((key_id, public))
}

pub fn parse_signature(text: &str) -> Result<ParsedSignature, String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 4 || !lines[0].starts_with("untrusted comment:") || !lines[2].starts_with("trusted comment: ") {
        return Err("signature: not a minisign signature file".into());
    }
    let Some(raw) = b64decode(lines[1].trim()) else {
        return Err("signature: not base64".into());
    };
    let Some(global) = b64decode(lines[3].trim()) else {
        return Err("signature: not base64".into());
    };
    if raw.len() != 74 || (&raw[..2] != b"Ed" && &raw[..2] != b"ED") || global.len() != 64 {
        return Err("signature: unsupported minisign signature".into());
    }
    let mut alg = [0u8; 2];
    let mut key_id = [0u8; 8];
    let mut sig = [0u8; 64];
    let mut global_sig = [0u8; 64];
    alg.copy_from_slice(&raw[..2]);
    key_id.copy_from_slice(&raw[2..10]);
    sig.copy_from_slice(&raw[10..]);
    global_sig.copy_from_slice(&global);
    Ok(ParsedSignature {
        alg,
        key_id,
        sig,
        trusted: lines[2]["trusted comment: ".len()..].as_bytes().to_vec(),
        global_sig,
    })
}

pub fn minisign_verify(message: &[u8], signature_text: &str, keys: &[([u8; 8], [u8; 32])]) -> Result<String, String> {
    let parsed = parse_signature(signature_text)?;
    let matches: Vec<[u8; 32]> = keys
        .iter()
        .filter(|(kid, _)| *kid == parsed.key_id)
        .map(|(_, public)| *public)
        .collect();
    if matches.is_empty() {
        return Err("signature: signed by a key this build does not trust".into());
    }
    let hashed;
    let signed: &[u8] = if &parsed.alg == b"ED" {
        hashed = blake2b_512(message);
        &hashed
    } else {
        message
    };
    for public in matches {
        let mut combined = Vec::with_capacity(64 + parsed.trusted.len());
        combined.extend_from_slice(&parsed.sig);
        combined.extend_from_slice(&parsed.trusted);
        if verify(&public, signed, &parsed.sig) && verify(&public, &combined, &parsed.global_sig) {
            return Ok(String::from_utf8_lossy(&parsed.trusted).into_owned());
        }
    }
    Err("signature: invalid (manifest was altered or not signed by the release key)".into())
}

pub fn minisign_sign(message: &[u8], seed: &[u8; 32], key_id: &[u8; 8], trusted_comment: &str) -> String {
    let hashed = blake2b_512(message);
    let sig = sign(seed, &hashed);
    let trusted = trusted_comment.as_bytes();
    let mut combined = Vec::with_capacity(64 + trusted.len());
    combined.extend_from_slice(&sig);
    combined.extend_from_slice(trusted);
    let global_sig = sign(seed, &combined);
    let mut raw = Vec::with_capacity(74);
    raw.extend_from_slice(b"ED");
    raw.extend_from_slice(key_id);
    raw.extend_from_slice(&sig);
    format!(
        "untrusted comment: signature from memthena test key\n{}\ntrusted comment: {}\n{}\n",
        b64encode(&raw),
        trusted_comment,
        b64encode(&global_sig)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8032_empty_message() {
        let seed = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let public = public_key(&seed);
        assert_eq!(hex(&public), "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let sig = sign(&seed, b"");
        assert_eq!(
            hex(&sig),
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(verify(&public, b"", &sig));
    }

    #[test]
    fn minisign_roundtrip_and_python_vector() {
        let seed = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let public = public_key(&seed);
        let key_id = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let message = b"{\"hello\":\"world\"}\n";
        let signed = minisign_sign(message, &seed, &key_id, "memthena-update test");
        let trusted = minisign_verify(message, &signed, &[(key_id, public)]).unwrap();
        assert_eq!(trusted, "memthena-update test");
        assert!(minisign_verify(b"tampered", &signed, &[(key_id, public)]).is_err());
        let python_sig = "untrusted comment: signature from memthena test key\nRUQBAgMEBQYHCE/fTGZh8Jmi2zm6B2ywFpopzhnwLowv5svjoVl44AQbHvW5/7KsJS7agtr4X3UOugB0xu5E9X1FHwRyVzb5kgI=\ntrusted comment: memthena-update test\nUDv0qLNg6K0YLEW6im/nVRn3BigxiOdrXA3L+QFgmOnAzApVXvFFX6LMxn5oXElhMPjvM+0NvVRb6Ln/S0/UCw==\n";
        assert_eq!(minisign_verify(message, python_sig, &[(key_id, public)]).unwrap(), "memthena-update test");
        assert_eq!(signed, python_sig);
    }

    #[test]
    fn blake2b_empty() {
        assert_eq!(
            hex(&blake2b_512(b"")),
            "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
        );
    }

    fn hex32(text: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
}
