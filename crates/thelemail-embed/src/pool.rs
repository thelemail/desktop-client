pub const DIMENSIONS: usize = 384;
pub const VECTOR_BYTES: usize = DIMENSIONS * 2;

pub fn mean_pool(hidden: &[f32], tokens: usize) -> Option<[f32; DIMENSIONS]> {
    if tokens == 0 || hidden.len() != tokens * DIMENSIONS {
        return None;
    }
    let mut out = [0f32; DIMENSIONS];
    for row in hidden.as_chunks::<DIMENSIONS>().0 {
        for (o, h) in out.iter_mut().zip(row) {
            *o += *h;
        }
    }
    let count = tokens as f32;
    for o in &mut out {
        *o /= count;
    }
    Some(out)
}

pub fn normalized(v: &[f32; DIMENSIONS]) -> Option<[f32; DIMENSIONS]> {
    let mut sum = 0f64;
    for x in v {
        if !x.is_finite() {
            return None;
        }
        sum += f64::from(*x) * f64::from(*x);
    }
    let norm = sum.sqrt();
    if !norm.is_finite() || norm == 0.0 {
        return None;
    }
    let mut out = [0f32; DIMENSIONS];
    for (o, x) in out.iter_mut().zip(v) {
        *o = (f64::from(*x) / norm) as f32;
    }
    Some(out)
}

pub fn to_half(value: f32) -> u16 {
    let x = value.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32;
    let mut mant = x & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mant != 0 { 0x200 } else { 0 };
    }
    let mut e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        mant |= 0x80_0000;
        let shift = (14 - e) as u32;
        let half = 1u32 << (shift - 1);
        let mut m = mant >> shift;
        let rest = mant & ((1 << shift) - 1);
        if rest > half || (rest == half && m & 1 == 1) {
            m += 1;
        }
        return sign | m as u16;
    }
    let mut m = mant >> 13;
    let rest = mant & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && m & 1 == 1) {
        m += 1;
        if m == 0x400 {
            m = 0;
            e += 1;
            if e >= 0x1f {
                return sign | 0x7c00;
            }
        }
    }
    sign | ((e as u16) << 10) | m as u16
}

pub fn from_half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1f32 } else { 1f32 };
    let exp = i32::from((h >> 10) & 0x1f);
    let mant = f32::from(h & 0x3ff);
    match exp {
        0 => sign * mant * 2f32.powi(-24),
        0x1f if mant != 0.0 => f32::NAN,
        0x1f => sign * f32::INFINITY,
        _ => sign * (1.0 + mant / 1024.0) * 2f32.powi(exp - 15),
    }
}

pub fn encode_half(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| to_half(*x).to_le_bytes()).collect()
}

pub fn decode_half(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| from_half(u16::from_le_bytes(*b)))
        .collect()
}
