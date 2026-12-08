//! Deliberately conservative text matching, not a general license classifier.
pub const MIT: &str = include_str!("../resources/licenses/MIT.txt");
pub const APACHE: &str = include_str!("../resources/licenses/Apache-2.0.txt");

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn matches(license: &str, text: &str) -> bool {
    match license {
        "apache-2.0" => {
            let standard = normalized(APACHE);
            let input = normalized(text);
            if input == standard {
                return true;
            }
            // Replacing one <=160-char copyright line (up to 640 UTF-8 bytes) cannot reconcile vastly different lengths.
            if input.len() < standard.len().saturating_sub(64) || input.len() > standard.len() + 640
            {
                return false;
            }
            // The appendix explicitly permits filling its copyright example.
            // Replacing one complete line must restore the entire standard text.
            let mut candidates = 0usize;
            text.lines().any(|line| {
                let Some(field) = line.trim().strip_prefix("Copyright ") else {
                    return false;
                };
                let bytes = field.as_bytes();
                if !(bytes.len() > 5
                    && bytes[..4].iter().all(u8::is_ascii_digit)
                    && bytes[4] == b' '
                    && field[5..].chars().count() <= 160)
                {
                    return false;
                }
                candidates += 1;
                if candidates > 8 {
                    return false;
                }
                normalized(&text.replacen(line, "Copyright [yyyy] [name of copyright owner]", 1))
                    == standard
            })
        }
        "mit" => {
            let Some(start) = text.find("Permission is hereby granted") else {
                return false;
            };
            let prefix: Vec<_> = text[..start]
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            let header_valid = match prefix.as_slice() {
                [copyright] => copyright.starts_with("Copyright (c) ") && copyright.len() > 14,
                ["MIT License", copyright] => {
                    copyright.starts_with("Copyright (c) ") && copyright.len() > 14
                }
                _ => false,
            };
            let standard = &MIT[MIT
                .find("Permission is hereby granted")
                .expect("embedded MIT template")..];
            header_valid && normalized(&text[start..]) == normalized(standard)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_repeated_copyright_input_fails_fast_without_dos() {
        let payload = "Copyright 2026 a\n".repeat(10_000);
        assert!(!matches("apache-2.0", &payload));
        assert!(matches("apache-2.0", APACHE));
        let filled = APACHE.replace(
            "Copyright [yyyy] [name of copyright owner]",
            "Copyright 2026 Example Org",
        );
        assert!(matches("apache-2.0", &filled));
        // Over 8 candidate copyright lines inside an Apache-sized document fails cleanly.
        let many_lines = format!(
            "{}{}",
            "Copyright 2026 Fake Org\n".repeat(10),
            &APACHE[..APACHE.len() - 200]
        );
        assert!(!matches("apache-2.0", &many_lines));
    }
}
