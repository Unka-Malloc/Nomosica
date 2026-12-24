use crate::{NomosicaError, Result};
use sha2::{Digest, Sha256};

pub const DEFAULT_SKETCH_DIM: usize = 128;
const EPS: f64 = 1e-9;

#[derive(Debug, Clone)]
pub struct CorridorFrame {
    pub origin: Vec<f32>,
    pub goal: Vec<f32>,
    pub axis_unit: Vec<f32>,
    pub origin_unit: Vec<f32>,
    pub span_norm: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    pub directional_s: f64,
    pub raw_ratio: f64,
    pub deviation_norm: f64,
    pub deviation_unit: Vec<f32>,
    pub step_alignment: f64,
}

impl CorridorFrame {
    pub fn new(origin: Vec<f32>, goal: Vec<f32>) -> Result<Self> {
        if origin.is_empty() {
            return Err(NomosicaError::InvalidArgument(
                "corridor vectors must not be empty".into(),
            ));
        }
        if origin.len() != goal.len() {
            return Err(NomosicaError::DimensionMismatch {
                expected: origin.len(),
                actual: goal.len(),
            });
        }
        let diff: Vec<f32> = goal.iter().zip(&origin).map(|(g, o)| g - o).collect();
        let span = l2_norm(&diff);
        let axis_unit = if span > EPS {
            scale(&diff, (1.0 / span) as f32)
        } else {
            normalize_or_basis(&goal)
        };
        let origin_unit = normalize_or_basis(&origin);
        Ok(Self {
            origin,
            goal,
            axis_unit,
            origin_unit,
            span_norm: span.max(1e-4),
        })
    }

    pub fn project(&self, prev_state: &[f32], state: &[f32]) -> Result<Projection> {
        if state.len() != self.origin.len() {
            return Err(NomosicaError::DimensionMismatch {
                expected: self.origin.len(),
                actual: state.len(),
            });
        }
        if prev_state.len() != self.origin.len() {
            return Err(NomosicaError::DimensionMismatch {
                expected: self.origin.len(),
                actual: prev_state.len(),
            });
        }
        let disp: Vec<f32> = state.iter().zip(&self.origin).map(|(x, o)| x - o).collect();
        let proj_len = dot(&disp, &self.axis_unit);
        let raw_ratio = proj_len / self.span_norm;
        let directional_s = raw_ratio.clamp(0.0, 1.0);

        let residual: Vec<f32> = disp
            .iter()
            .zip(&self.axis_unit)
            .map(|(d, u)| *d - (proj_len as f32) * *u)
            .collect();
        let res_norm = l2_norm(&residual);
        let deviation_norm = res_norm / self.span_norm;
        let deviation_unit = if res_norm > EPS {
            scale(&residual, (1.0 / res_norm) as f32)
        } else {
            vec![0.0; self.origin.len()]
        };

        let step_vec: Vec<f32> = state.iter().zip(prev_state).map(|(x, p)| x - p).collect();
        let rem_vec: Vec<f32> = self
            .goal
            .iter()
            .zip(prev_state)
            .map(|(g, p)| g - p)
            .collect();
        let step_alignment = cosine(&step_vec, &rem_vec);

        Ok(Projection {
            directional_s,
            raw_ratio,
            deviation_norm,
            deviation_unit,
            step_alignment,
        })
    }
}

pub fn corridor_affinity(a: &CorridorFrame, b: &CorridorFrame) -> f64 {
    if a.axis_unit.len() != b.axis_unit.len() {
        return 0.0;
    }
    let dir_cos = dot(&a.axis_unit, &b.axis_unit).clamp(-1.0, 1.0);
    if dir_cos <= 0.0 {
        return 0.0;
    }
    let orig_cos = dot(&a.origin_unit, &b.origin_unit)
        .clamp(-1.0, 1.0)
        .max(0.0);
    0.7 * dir_cos + 0.3 * orig_cos
}

pub fn sketch_text(text: &str, dim: usize) -> Vec<f32> {
    let d = dim.max(8);
    let mut acc = vec![0.0f32; d];
    for raw in text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | ':' | '(' | ')' | '[' | ']' | '{' | '}')
    }) {
        let tok = raw.trim().to_ascii_lowercase();
        if tok.is_empty() {
            continue;
        }
        accumulate_feature(&mut acc, tok.as_bytes(), 1.0);
        if tok.contains('/') || tok.contains('.') || tok.contains('_') || tok.contains('-') {
            for seg in tok.split(['/', '.', '_', '-']) {
                if seg.len() >= 2 {
                    accumulate_feature(&mut acc, seg.as_bytes(), 0.65);
                }
            }
        }
        let chars: Vec<char> = tok.chars().collect();
        if chars.len() >= 3 {
            for win in chars.windows(3).take(16) {
                let mut buf = String::with_capacity(12);
                for ch in win {
                    buf.push(*ch);
                }
                accumulate_feature(&mut acc, buf.as_bytes(), 0.25);
            }
        }
    }
    normalize_or_basis(&acc)
}

fn accumulate_feature(acc: &mut [f32], bytes: &[u8], weight: f32) {
    let digest = Sha256::digest(bytes);
    let h1 = u64::from_le_bytes(digest[0..8].try_into().unwrap());
    let h2 = u64::from_le_bytes(digest[8..16].try_into().unwrap());
    let idx1 = (h1 as usize) % acc.len();
    let sign1 = if (h1 >> 63) == 0 { 1.0 } else { -1.0 };
    acc[idx1] += sign1 * weight;
    let idx2 = (h2 as usize) % acc.len();
    let sign2 = if (h2 >> 63) == 0 { 1.0 } else { -1.0 };
    acc[idx2] += sign2 * (weight * 0.5);
}

pub fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (*x as f64) * (*y as f64))
        .sum()
}

pub fn l2_norm(v: &[f32]) -> f64 {
    dot(v, v).sqrt()
}

pub fn cosine(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let na = l2_norm(a);
    let nb = l2_norm(b);
    if na <= EPS || nb <= EPS {
        return 0.0;
    }
    (dot(a, b) / (na * nb)).clamp(-1.0, 1.0)
}

pub fn normalize_or_basis(v: &[f32]) -> Vec<f32> {
    if v.is_empty() {
        return Vec::new();
    }
    let n = l2_norm(v);
    if n > EPS {
        scale(v, (1.0 / n) as f32)
    } else {
        let mut out = vec![0.0; v.len()];
        out[0] = 1.0;
        out
    }
}

fn scale(v: &[f32], factor: f32) -> Vec<f32> {
    v.iter().map(|x| *x * factor).collect()
}

pub fn encode_f32_le(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn decode_f32_le(bytes: &[u8]) -> Result<Vec<f32>> {
    if !bytes.len().is_multiple_of(4) {
        return Err(NomosicaError::InvalidArgument(
            "corrupted f32 vector blob length".into(),
        ));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect())
}
