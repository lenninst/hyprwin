//! Tarifas de la API de Anthropic (USD por millón de tokens), según la documentación
//! de diciembre de 2026. Escritura de caché: 1,25× la entrada (5 min) y 2× (1 h).
//! Lectura de caché: un múltiplo de la entrada que depende del modelo.

use crate::data::Usage;

struct Rate { input: f64, output: f64, read: f64 }

const fn r(input: f64, output: f64, read: f64) -> Rate { Rate { input, output, read } }

/// Los nombres más específicos van primero: "opus-5-5" antes que "opus-5".
const TABLE: &[(&str, Rate)] = &[
    ("fable-5-2", r(8.0, 40.0, 0.025)), ("mythos-5-2", r(8.0, 40.0, 0.025)),
    ("fable-5-1", r(10.0, 50.0, 0.025)), ("mythos-5-1", r(10.0, 50.0, 0.025)),
    ("fable-5", r(10.0, 50.0, 0.1)), ("mythos-5", r(10.0, 50.0, 0.1)),
    ("opus-5-5", r(4.0, 20.0, 0.05)),
    ("opus-5", r(5.0, 25.0, 0.1)), ("opus-4-8", r(5.0, 25.0, 0.1)), ("opus-4-7", r(5.0, 25.0, 0.1)),
    ("opus-4-6", r(5.0, 25.0, 0.1)), ("opus-4-5", r(5.0, 25.0, 0.1)),
    ("sonnet-5-5", r(2.0, 10.0, 0.05)), ("sonnet-5", r(2.0, 10.0, 0.1)),
    ("sonnet-4", r(3.0, 15.0, 0.1)),
    ("haiku-5-5", r(0.1, 0.5, 0.1)), ("haiku-4-5", r(1.0, 5.0, 0.1)),
];

/// Coste en USD de una llamada, o `None` si el modelo no está en la tabla.
pub fn cost(model: &str, u: &Usage, fast: bool) -> Option<f64> {
    let (_, t) = TABLE.iter().find(|(k, _)| model.contains(k))?;
    let (mut i, mut o) = (t.input, t.output);
    // Haiku 5.5 tiene una segunda tarifa para prompts de más de 100K tokens.
    if model.contains("haiku-5-5") && u.prompt() > 100_000 { (i, o) = (0.5, 2.5) }
    if fast { (i, o) = (i * 2.0, o * 2.0) }
    let usd = u.input as f64 * i + u.output as f64 * o + u.read as f64 * i * t.read
        + u.write5m as f64 * i * 1.25 + u.write1h as f64 * i * 2.0;
    Some(usd / 1e6)
}

/// "claude-opus-5-5" → "opus 5.5".
pub fn short(model: &str) -> String {
    let m = model.trim_start_matches("claude-");
    let mut parts = m.split('-').filter(|p| p.len() < 8); // quita sufijos de fecha
    let Some(name) = parts.next() else { return m.into() };
    let ver: Vec<_> = parts.collect();
    if ver.is_empty() { name.into() } else { format!("{name} {}", ver.join(".")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_5_5() {
        let u = Usage { input: 1_000_000, output: 1_000_000, read: 1_000_000, write5m: 1_000_000, write1h: 1_000_000 };
        // 4 + 20 + 0,20 + 5 + 8
        assert!((cost("claude-opus-5-5", &u, false).unwrap() - 37.2).abs() < 1e-9);
        assert!(cost("claude-desconocido", &u, false).is_none());
    }

    #[test]
    fn especifico_antes_que_general() {
        let u = Usage { input: 1_000_000, ..Default::default() };
        assert_eq!(cost("claude-opus-5", &u, false), Some(5.0));
        assert_eq!(cost("claude-sonnet-4-6", &u, false), Some(3.0));
        assert_eq!(short("claude-opus-5-5"), "opus 5.5");
        assert_eq!(short("claude-haiku-4-5-20251001"), "haiku 4.5");
    }
}
