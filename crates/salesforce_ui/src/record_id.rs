use std::ops::Range;

const CHECKSUM_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ012345";

fn checksum_suffix(id15: &[u8]) -> [u8; 3] {
    let mut suffix = [0u8; 3];
    for (index, chunk) in id15.chunks(5).enumerate() {
        let bits = chunk
            .iter()
            .enumerate()
            .filter(|(_, byte)| byte.is_ascii_uppercase())
            .fold(0usize, |bits, (position, _)| bits | (1 << position));
        suffix[index] = CHECKSUM_ALPHABET[bits];
    }
    suffix
}

/// Real Ids carry digits in the three characters after the two-character instance code, and a
/// valid 18-character Id carries a case checksum. The instance code itself is usually letters,
/// so it is not constrained.
fn is_record_id(token: &[u8]) -> bool {
    let well_formed = (token.len() == 15 || token.len() == 18)
        && token[5..8].iter().all(u8::is_ascii_digit)
        && token.iter().any(u8::is_ascii_alphabetic)
        && token.iter().filter(|byte| byte.is_ascii_digit()).count() >= 3;
    well_formed && (token.len() == 15 || checksum_suffix(&token[..15]) == token[15..])
}

pub fn find_ids(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut start = None;
    for index in 0..=bytes.len() {
        let alphanumeric = bytes.get(index).is_some_and(u8::is_ascii_alphanumeric);
        match (start, alphanumeric) {
            (None, true) => start = Some(index),
            (Some(from), false) => {
                start = None;
                let joined = (from > 0 && bytes[from - 1] == b'_')
                    || bytes.get(index) == Some(&b'_');
                if !joined && is_record_id(&bytes[from..index]) {
                    found.push(from..index);
                }
            }
            _ => {}
        }
    }
    found
}

pub fn is_id(text: &str) -> bool {
    find_ids(text) == [0..text.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: [&str; 6] = [
        "001WU00002IWSxzYAH",
        "005WU00001AoBLNYA3",
        "003WU00001s6JefYAE",
        "01pWU00000TGQyjYAH",
        "00eWU00000QT2c9YAD",
        "001WU00002IWXT1YAP",
    ];

    #[test]
    fn real_ids_are_found_in_both_lengths() {
        for id in REAL {
            assert!(is_id(id), "{id}");
            assert!(is_id(&id[..15]), "{id}");
        }
        assert!(is_id("00Dxx0000001gEL"));
    }

    #[test]
    fn a_wrong_checksum_is_rejected() {
        assert!(!is_id("001WU00002IWSxzYAX"));
        assert!(!is_id("001wu00002IWSxzYAH"));
    }

    #[test]
    fn ids_are_found_inside_log_text() {
        let line = "12:00:01.5|ENTRY|[EXTERNAL]|01pWU00000TGQyjYAH|Foo.bar() Id=001WU00002IWSxz, next";
        let ids: Vec<&str> = find_ids(line).into_iter().map(|range| &line[range]).collect();
        assert_eq!(ids, ["01pWU00000TGQyjYAH", "001WU00002IWSxz"]);
    }

    #[test]
    fn log_noise_is_not_an_id() {
        for noise in [
            "CUMULATIVE_LIMIT_USAGE",
            "Number_of_SOQL_queries",
            "Maximum_CPU_time_10000",
            "123456789012345",
            "da39a3ee5e6b4b0d3255bfef95601890afd80709",
            "a3f0b1c2d3e4f5a",
            "001WU00002IWSxz_Extra",
            "x001WU00002IWSxzYAHy",
            "0123456789ABCDEF01",
        ] {
            assert!(find_ids(noise).is_empty(), "{noise}");
        }
    }
}
