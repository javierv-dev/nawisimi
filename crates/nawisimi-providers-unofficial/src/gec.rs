//! Token `Sec-MS-GEC` que el servicio de lectura de Edge exige al abrir el WebSocket.
//!
//! Protocolo: `edge_tts/drm.py` de rany2/edge-tts (`generate_sec_ms_gec_v2`, rama master,
//! diciembre de 2026): https://github.com/rany2/edge-tts. El token es un resumen de la hora
//! (en ticks de Windows, redondeada a 5 minutos) más el token de confianza del cliente. Es una
//! variante de SHA-256 con constantes propias más un segundo resumen (CS64); no es SHA-256
//! estándar, por eso se porta tal cual y se prueba con valores generados por la implementación
//! de Python. Si el servicio cambia el algoritmo, estas pruebas siguen pasando y la falla se ve
//! en la prueba real `#[ignore]` de `edge_tts`.

/// Segundos entre 1601-01-01 (época de Windows) y 1970-01-01 (época Unix).
const WIN_EPOCH: i64 = 11_644_473_600;

/// Token público que el propio Edge lleva incrustado.
pub(crate) const TRUSTED_CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";

const SHA256_INITIAL: [u32; 8] = [
    0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
];
const SHA256_STATE: [u32; 8] = [
    0xFD9FBEA2, 0x91243CE7, 0xBE499094, 0xCD2E1E0A, 0x6C006F49, 0x04BD35AB, 0xFEB0A7E4, 0x03EFFBD2,
];
const SHA256_SCHEDULE: [u32; 14] = [
    0xEB24BF9E, 0x1558691F, 0xA0C09EE2, 0x0CFA32BA, 0xA622EE8C, 0xD1DD9491, 0xC0DD25A0, 0xF9E70AB6,
    0xF0C31573, 0x7058CE4E, 0x7188E606, 0x00E5AB33, 0xD258B060, 0x72766564,
];
const ROUND_CONSTANTS: [u32; 64] = [
    0x428A2F98, 0x71374491, 0xB5C0FBCF, 0xE9B5DBA5, 0x3956C25B, 0x59F111F1, 0x923F82A4, 0xAB1C5ED5,
    0xD807AA98, 0x12835B01, 0x243185BE, 0x550C7DC3, 0x72BE5D74, 0x80DEB1FE, 0x9BDC06A7, 0xC19BF174,
    0xE49B69C1, 0xEFBE4786, 0x0FC19DC6, 0x240CA1CC, 0x2DE92C6F, 0x4A7484AA, 0x5CB0A9DC, 0x76F988DA,
    0x983E5152, 0xA831C66D, 0xB00327C8, 0xBF597FC7, 0xC6E00BF3, 0xD5A79147, 0x06CA6351, 0x14292967,
    0x27B70A85, 0x2E1B2138, 0x4D2C6DFC, 0x53380D13, 0x650A7354, 0x766A0ABB, 0x81C2C92E, 0x92722C85,
    0xA2BFE8A1, 0xA81A664B, 0xC24B8B70, 0xC76C51A3, 0xD192E819, 0xD6990624, 0xF40E3585, 0x106AA070,
    0x19A4C116, 0x1E376C08, 0x2748774C, 0x34B0BCB5, 0x391C0CB3, 0x4ED8AA4A, 0x5B9CCA4F, 0x682E6FF3,
    0x748F82EE, 0x78A5636F, 0x84C87814, 0x8CC70208, 0x90BEFFFA, 0xA4506CEB, 0xBEF9A3F7, 0xC67178F2,
];
const CS64_COEFFICIENTS: [(u32, u32); 14] = [
    (0xE82E91B1, 0xB32700D0),
    (0x44DE24C6, 0x88DFF51D),
    (0x3BEB65BC, 0x29514038),
    (0xC89C5933, 0xB328CBDF),
    (0x8D1EC211, 0xD405B4D5),
    (0x314EF5D5, 0x26E55F3C),
    (0xE92491B1, 0x607801C6),
    (0xF0A5B9D5, 0x82B2C1FB),
    (0x06064CF3, 0xFA51A3DA),
    (0xDA79FA60, 0x207CC464),
    (0xBED20560, 0x3C3C74F3),
    (0x89F9C9F8, 0xD2D14B61),
    (0x35FA38C6, 0xBB04A2C1),
    (0xCB49E3C6, 0xC5626167),
];
const SHA256_ADJUSTMENT: u32 = 0xC9DC_06A7;
const SHA256_SIGMA0_ADJUSTMENT: u32 = 0x059C_0B80;
const SHA256_SIGMA1_ADJUSTMENT: u32 = 0x000B_92C0;
const CS64_FACTOR: u32 = 0x8289_3933;
const CS64_ADJUSTMENT0: u32 = 0xF2F9_0B1A;
const CS64_ADJUSTMENT1: u32 = 0x0B1A_0000;

fn rol16(value: u32) -> u32 {
    value.rotate_left(16)
}

fn sigma0(value: u32) -> u32 {
    value.rotate_right(7) ^ value.rotate_right(18) ^ (value >> 3)
}

fn sigma1(value: u32) -> u32 {
    value.rotate_right(17) ^ value.rotate_right(19) ^ (value >> 10)
}

/// Rondas de SHA-256 desde `first_round`. En la primera ronda 14 la constante 14 va ajustada.
fn sha256_rounds(state: [u32; 8], words: &[u32; 64], first_round: usize) -> [u32; 8] {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
    for index in first_round..64 {
        let constant = if first_round == 14 && index == 14 {
            SHA256_ADJUSTMENT
        } else {
            ROUND_CONSTANTS[index]
        };
        let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = g ^ (e & (f ^ g));
        let t1 = h
            .wrapping_add(sum1)
            .wrapping_add(choose)
            .wrapping_add(constant)
            .wrapping_add(words[index]);
        let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) | (c & (a | b));
        let t2 = sum0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    [a, b, c, d, e, f, g, h]
}

/// Completa las palabras `first..64` del calendario de mensajes de SHA-256.
fn expand_schedule(words: &mut [u32; 64], first: usize) {
    for index in first..64 {
        words[index] = sigma1(words[index - 2])
            .wrapping_add(words[index - 7])
            .wrapping_add(sigma0(words[index - 15]))
            .wrapping_add(words[index - 16]);
    }
}

fn add_states(left: [u32; 8], right: [u32; 8]) -> [u32; 8] {
    let mut out = [0; 8];
    for (slot, (x, y)) in out.iter_mut().zip(left.into_iter().zip(right)) {
        *slot = x.wrapping_add(y);
    }
    out
}

/// Estado inicial: el primer bloque de 64 bytes (57 fijos y los 7 primeros bytes del dato) ya
/// viene precalculado en las constantes.
fn sha256_init(prefix: [u8; 7]) -> [u32; 8] {
    let mut words = [0u32; 64];
    words[14] = u32::from_be_bytes([0, prefix[0], prefix[1], prefix[2]]);
    words[15] = u32::from_be_bytes([prefix[3], prefix[4], prefix[5], prefix[6]]);
    for index in 16..30 {
        let mut value = SHA256_SCHEDULE[index - 16];
        let from_two_back = sigma1(words[index - 2]);
        value = value.wrapping_add(if index == 16 {
            from_two_back ^ SHA256_SIGMA1_ADJUSTMENT
        } else {
            from_two_back
        });
        if index >= 21 {
            value = value.wrapping_add(words[index - 7]);
        }
        if index >= 29 {
            let from_fifteen_back = sigma0(words[index - 15]);
            value = value.wrapping_add(if index == 29 {
                from_fifteen_back ^ SHA256_SIGMA0_ADJUSTMENT
            } else {
                from_fifteen_back
            });
        }
        words[index] = value;
    }
    words[30] = sigma1(words[28])
        .wrapping_add(words[23])
        .wrapping_add(sigma0(words[15]))
        .wrapping_add(words[14])
        .wrapping_add(SHA256_ADJUSTMENT)
        .wrapping_sub(ROUND_CONSTANTS[14]);
    expand_schedule(&mut words, 31);
    let working = sha256_rounds(SHA256_STATE, &words, 14);
    add_states(SHA256_INITIAL, working)
}

fn sha256_digest(data: &[u8]) -> [u8; 32] {
    let length = 57 + data.len();
    let mut prefix = [0u8; 7];
    prefix.copy_from_slice(&data[..7]);
    let mut padded = data[7..].to_vec();
    padded.push(0x80);
    // Relleno estándar de SHA-256: deja el bloque en 56 bytes antes de la longitud.
    let zeros = (55 + 64 - length % 64) % 64;
    padded.extend(std::iter::repeat_n(0u8, zeros));
    padded.extend_from_slice(&((length as u64) * 8).to_be_bytes());

    let mut state = sha256_init(prefix);
    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut words = [0u32; 64];
        for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        expand_schedule(&mut words, 16);
        state = add_states(state, sha256_rounds(state, &words, 0));
    }
    let mut out = [0u8; 32];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *chunk = word.to_be_bytes();
    }
    out
}

/// Palabras little-endian de `0x00 + data`, con relleno de ceros hasta una cantidad par.
fn words_le_even(data: &[u8]) -> Vec<u32> {
    let mut bytes = vec![0u8];
    bytes.extend_from_slice(data);
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    let mut words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect();
    if !words.len().is_multiple_of(2) {
        words.push(0);
    }
    words
}

fn cs64_digest(data: &[u8], digest: &[u8; 32]) -> (u32, u32) {
    let key_a = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]) | 1;
    let key_b = u32::from_le_bytes([digest[4], digest[5], digest[6], digest[7]]) | 1;
    let factors = [
        key_a.wrapping_mul(CS64_FACTOR),
        key_b.wrapping_mul(CS64_FACTOR),
    ];
    let mut terms: Vec<u32> = Vec::new();
    let mut offsets: Vec<u32> = Vec::new();
    for (index, (coefficient, offset)) in CS64_COEFFICIENTS.iter().enumerate() {
        terms.push(coefficient.wrapping_mul(factors[index % 2]));
        offsets.push(*offset);
    }
    for (index, word) in words_le_even(data).into_iter().enumerate() {
        let even = index % 2 == 0;
        let mut term = word.wrapping_mul(if even { key_a } else { key_b });
        let mut offset = rol16(word).wrapping_mul(if even { 0xEF05_69FB } else { 0xC317_13DB });
        if index == 0 {
            term = term.wrapping_add(CS64_ADJUSTMENT0.wrapping_mul(factors[0]));
            offset = offset.wrapping_add(CS64_ADJUSTMENT1);
        }
        terms.push(term);
        offsets.push(offset);
    }

    let (mut swap_acc, mut swap_last, mut state, mut acc) = (0u32, 0u32, 0u32, 0u32);
    for index in (0..terms.len()).step_by(2) {
        let (x, y) = (terms[index], terms[index + 1]);

        let t = rol16(offsets[index].wrapping_add(x));
        let q = t.wrapping_mul(0x76F5_0F34);
        swap_acc = swap_acc.wrapping_add(rol16(q).wrapping_mul(0xC3EF_EA97).wrapping_add(q));
        let t = rol16(offsets[index + 1].wrapping_add(y));
        let q = t.wrapping_mul(0x1881_CE3C);
        swap_last = rol16(q).wrapping_mul(0x35BD_1EC9).wrapping_add(q);
        swap_acc = swap_acc.wrapping_add(swap_last);

        state = state.wrapping_mul(key_a).wrapping_add(x);
        state = rol16(state).wrapping_mul(0xCF98_B111);
        state = rol16(state).wrapping_mul(0x8708_5B9F);
        state = rol16(state).wrapping_mul(0x12CE_B96D);
        state = rol16(state).wrapping_mul(0x257E_1D83);
        acc = acc.wrapping_add(state);
        let mut t = state.wrapping_mul(key_b).wrapping_add(y);
        t = rol16(t).wrapping_mul(0xA274_16F5);
        t = rol16(t).wrapping_mul(0xD383_96FF);
        state = rol16(rol16(t).wrapping_mul(0x7C93_2B89)).wrapping_mul(0xBFA4_9F69);
        acc = acc.wrapping_add(state);
    }
    (swap_last ^ state, swap_acc ^ acc)
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Token para el instante `unix_seconds` (segundos desde 1970, ya corregidos por el desfase del
/// reloj). Cambia cada 5 minutos.
pub(crate) fn sec_ms_gec(unix_seconds: i64) -> String {
    let ticks = unix_seconds + WIN_EPOCH;
    let ticks = (ticks - ticks.rem_euclid(300)) * 10_000_000;
    let data = format!("{ticks}{TRUSTED_CLIENT_TOKEN}").into_bytes();
    let digest = sha256_digest(&data);
    let (first, second) = cs64_digest(&data, &digest);
    let mut cs64 = Vec::with_capacity(8);
    cs64.extend_from_slice(&first.to_le_bytes());
    cs64.extend_from_slice(&second.to_le_bytes());
    format!("{}-{}", hex_upper(&cs64), hex_upper(&digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Valores generados con `generate_sec_ms_gec_v2` de edge-tts (Python) para esos instantes.
    const VECTORS: [(i64, &str); 4] = [
        (
            0,
            "52BC7A17B50DFEC9-28C4394775C8751CD2F6859C030C06DB1489ACAB3B3A7651831FC26895177ED6",
        ),
        (
            1_700_000_000,
            "2CD23A2CA0B2595A-F3C846C370E05F9CC83ACC5F995C5F5D87A4D0F14CE8936A0F902E64099E38A2",
        ),
        (
            1_797_740_000,
            "5374E41C42F47ECF-C2E329F901FF2F7BFFFEAB8B37FA3385AFD8C5756EB026A25B7E14EF8788D864",
        ),
        (
            1_797_740_299,
            "FF6B25568D95212B-8E8A79F79D7F601AD9C3A2024B03312346E61C2044F0316D16BA6C6488F19E46",
        ),
    ];

    #[test]
    fn matches_the_python_reference() {
        for (seconds, expected) in VECTORS {
            assert_eq!(sec_ms_gec(seconds), expected, "instante {seconds}");
        }
    }

    #[test]
    fn is_stable_inside_a_five_minute_window() {
        // 1_797_740_299 y 1_797_740_300 caen en la misma ventana: la referencia da el mismo token.
        assert_eq!(sec_ms_gec(1_797_740_300), VECTORS[3].1);
        assert_ne!(sec_ms_gec(1_797_740_000 + 300), VECTORS[2].1);
    }
}
