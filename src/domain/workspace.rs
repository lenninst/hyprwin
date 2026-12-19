//! Numeración de workspaces: cada monitor tiene su propio bloque de `PER` workspaces.
//!
//! El id de un workspace es `bloque * PER + número`, con el número de 0 a `PER - 1`.
//! El bloque 0 es el del primer monitor que se vio; el scratchpad es único y usa `SCRATCH`.

/// Workspaces de cada monitor (teclas 1..0).
pub const PER: usize = 10;
/// Id del scratchpad, compartido por todos los monitores.
pub const SCRATCH: usize = usize::MAX;

/// Bloque (monitor) al que pertenece un workspace.
pub fn block(s: usize) -> usize { s / PER }
/// Número del workspace dentro de su monitor, de 0 a `PER - 1`.
pub fn local(s: usize) -> usize { s % PER }
/// Id del workspace `n` (desde 0) del bloque `b`.
pub fn id(b: usize, n: usize) -> usize { b * PER + n }
/// Ids de los workspaces de un bloque.
pub fn range(b: usize) -> std::ops::Range<usize> { id(b, 0)..id(b + 1, 0) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeracion() {
        assert_eq!(id(0, 3), 3);
        assert_eq!(id(1, 0), 10);
        assert_eq!((block(23), local(23)), (2, 3));
        assert_eq!(range(1), 10..20);
        assert!(!range(0).contains(&SCRATCH));
    }
}
