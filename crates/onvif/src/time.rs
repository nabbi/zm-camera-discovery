//! UTC date arithmetic for WS-Security timestamps (days-from-civil algorithm).

pub fn to_unix(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60 + ss
}

pub fn iso(unix: i64) -> String {
    let (days, secs) = (unix.div_euclid(86_400) + 719_468, unix.rem_euclid(86_400));
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trips() {
        for (parts, unix, text) in [
            ((1970, 1, 1, 0, 0, 0), 0, "1970-01-01T00:00:00Z"),
            ((2000, 2, 29, 12, 0, 1), 951_825_601, "2000-02-29T12:00:01Z"),
            (
                (2026, 12, 26, 0, 0, 0),
                1_798_243_200,
                "2026-12-26T00:00:00Z",
            ),
        ] {
            let (y, m, d, h, mi, s) = parts;
            assert_eq!(super::to_unix(y, m, d, h, mi, s), unix);
            assert_eq!(super::iso(unix), text);
        }
    }
}
