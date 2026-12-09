//! Civil-date / instant parsing helpers (extracted from `trade.rs` for
//! file-size hygiene). Pure functions, no I/O.

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days-from-civil (Howard Hinnant's algorithm), proleptic Gregorian.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Parse `YYYY-MM-DD` + optional `HH:MM[:SS[.fff]]` into epoch ms (UTC
/// civil). Returns `None` for shapes JS `Date` would reject here.
pub fn parse_naive_ms(date: &str, time: &str) -> Option<i64> {
    let (y, mo, d) = parse_date(date)?;
    let (h, mi, sec, ms) = if time.is_empty() {
        (0, 0, 0, 0)
    } else {
        parse_time(time)?
    };
    let days = days_from_civil(y, mo, d);
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms)
}

fn parse_date(s: &str) -> Option<(i64, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let mo: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
        return None;
    }
    Some((y, mo, d))
}

fn parse_time(s: &str) -> Option<(i64, i64, i64, i64)> {
    let (main, frac_ms) = match s.split_once('.') {
        Some((m, f)) => {
            if f.is_empty() || !f.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let mut digits = f.to_string();
            while digits.len() < 3 {
                digits.push('0');
            }
            (m, digits[..3].parse::<i64>().ok()?)
        }
        None => (s, 0),
    };
    let parts: Vec<&str> = main.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let h: i64 = parts[0].parse().ok()?;
    let mi: i64 = parts[1].parse().ok()?;
    let sec: i64 = if parts.len() == 3 {
        parts[2].parse().ok()?
    } else {
        0
    };
    if !(0..24).contains(&h) || !(0..60).contains(&mi) || !(0..60).contains(&sec) {
        return None;
    }
    Some((h, mi, sec, frac_ms))
}

/// Heap-free parse of an ISO-ish instant (`openTime`/`closeTime` values):
/// `YYYY-MM-DD`, optional `[T ]HH:MM[:SS[.fff]]`, optional `Z`/`±HH:MM`.
/// Naive values are treated as UTC civil (differences between two naive
/// values are offset-invariant; mixed naive/Z pairs follow the same rule
/// the JS engine applies only up to the host offset — see report).
/// Returns `(epoch_ms, offset_minutes_from_utc)`.
pub fn parse_instant_ms(value: &str) -> Option<(i64, i64)> {
    let v = value.trim();
    if v.is_empty() {
        return None;
    }
    let (dt, offset_min) = if let Some(stripped) = v.strip_suffix('Z') {
        (stripped, 0)
    } else if let Some(pos) = find_tz_offset_start(v) {
        let off = parse_tz_offset(&v[pos..])?;
        (&v[..pos], off)
    } else {
        (v, 0)
    };
    let (date, time) = match dt.split_once(['T', ' ']) {
        Some((d, t)) => (d, t),
        None => (dt, ""),
    };
    let ms = parse_naive_ms(date, time)?;
    Some((ms - offset_min * 60_000, offset_min))
}

fn find_tz_offset_start(v: &str) -> Option<usize> {
    // Search after the time separator for a '+'/'-' starting ±HH:MM.
    let sep = v.find(['T', ' '])?;
    let rest = &v[sep + 1..];
    for (i, c) in rest.char_indices() {
        if (c == '+' || c == '-')
            && rest[i + 1..].len() >= 5
            && rest[i + 1..i + 3].bytes().all(|b| b.is_ascii_digit())
            && rest.as_bytes().get(i + 3) == Some(&b':')
        {
            return Some(sep + 1 + i);
        }
    }
    None
}

fn parse_tz_offset(s: &str) -> Option<i64> {
    // s is like "+02:00" or "-0530" (JS also accepts ±HHMM).
    let sign: i64 = if s.starts_with('-') { -1 } else { 1 };
    let body = &s[1..];
    let (hh, mm) = if let Some((h, m)) = body.split_once(':') {
        (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
    } else if body.len() == 4 {
        (
            body[..2].parse::<i64>().ok()?,
            body[2..].parse::<i64>().ok()?,
        )
    } else {
        return None;
    };
    if !(0..24).contains(&hh) || !(0..60).contains(&mm) {
        return None;
    }
    Some(sign * (hh * 60 + mm))
}
