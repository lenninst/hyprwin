//! Fechas sin dependencias: ISO 8601 → segundos Unix y desfase de la zona local.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

pub fn unix(t: SystemTime) -> i64 { t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

/// Días desde 1970-01-01 (algoritmo de Howard Hinnant).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// "2026-12-19T18:20:07.577Z" → segundos Unix (UTC).
pub fn parse(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 { return None }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    Some(days(n(0, 4)?, n(5, 7)?, n(8, 10)?) * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?)
}

/// Segundos que hay que sumar a UTC para obtener la hora local.
pub fn offset() -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let secs = |t: &SYSTEMTIME| days(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86400
        + t.wHour as i64 * 3600 + t.wMinute as i64 * 60 + t.wSecond as i64;
    let (mut l, mut u) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    unsafe { GetLocalTime(&mut l); GetSystemTime(&mut u) }
    ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900
}

/// Día local (número de días desde 1970) de un instante Unix.
pub fn day(t: i64, off: i64) -> i64 { (t + off).div_euclid(86400) }

/// (mes, día) de un número de día.
pub fn month_day(d: i64) -> (i64, i64) {
    let z = d + 719468;
    let doe = z - z.div_euclid(146097) * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    (if mp < 10 { mp + 3 } else { mp - 9 }, doy - (153 * mp + 2) / 5 + 1)
}

/// "ahora", "5 min", "3 h", "2 d".
pub fn ago(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => "ahora".into(),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86400 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso() {
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("2026-12-19T18:20:07.577Z"), Some(1797704407));
        assert_eq!(month_day(day(1797704407, 0)), (12, 19));
        assert_eq!(month_day(day(0, 0)), (1, 1));
    }
}
