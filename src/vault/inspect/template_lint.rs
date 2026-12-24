//! Static offline linter for Jinja2 chat templates and tokenizer metadata.
//! Never executes templates or treats findings as a malware verdict or grant.
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct TemplateFinding {
    pub path: String,
    pub severity: &'static str,
    pub code: &'static str,
    pub detail: String,
}

const JINJA_PATTERNS: &[(&str, &str)] = &[
    ("__class__", "attribute traversal referencing __class__"),
    ("__mro__", "attribute traversal referencing __mro__"),
    (
        "__subclasses__",
        "attribute traversal referencing __subclasses__",
    ),
    ("__globals__", "attribute traversal referencing __globals__"),
    (
        "__builtins__",
        "attribute traversal referencing __builtins__",
    ),
    ("__import__", "dynamic import pattern __import__"),
    (
        "cycler.__init__",
        "Jinja sandbox escape pattern cycler.__init__",
    ),
    (
        "joiner.__init__",
        "Jinja sandbox escape pattern joiner.__init__",
    ),
    (
        "namespace.__init__",
        "Jinja sandbox escape pattern namespace.__init__",
    ),
    (
        "lipsum.__globals__",
        "Jinja sandbox escape pattern lipsum.__globals__",
    ),
];

fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Inspect raw template text statically without executing or interpreting Jinja.
pub fn lint_template_text(path: &str, text: &str) -> Vec<TemplateFinding> {
    let mut findings = Vec::new();
    for &(needle, detail) in JINJA_PATTERNS {
        if text.contains(needle) {
            findings.push(TemplateFinding {
                path: path.to_owned(),
                severity: "high",
                code: "jinja_sandbox_pattern",
                detail: detail.to_owned(),
            });
        }
    }
    let bidi_count = text.chars().filter(|&ch| is_bidi_control(ch)).count();
    if bidi_count > 0 {
        findings.push(TemplateFinding {
            path: path.to_owned(),
            severity: "warning",
            code: "bidi_control_character",
            detail: format!("found {bidi_count} Unicode bidirectional control character(s)"),
        });
    }
    if text.contains('\0') {
        findings.push(TemplateFinding {
            path: path.to_owned(),
            severity: "high",
            code: "nul_byte_in_template",
            detail: "template contains an embedded NUL character".to_owned(),
        });
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_template_produces_no_findings() {
        let tpl = "{% for message in messages %}{{ message['role'] }}: {{ message['content'] }}\n{% endfor %}";
        assert!(lint_template_text("chat_template.jinja", tpl).is_empty());
    }

    #[test]
    fn flags_jinja_escapes_bidi_controls_and_nul() {
        let bad = "{{ ''.__class__.__mro__[1].__subclasses__() }}\u{202E}\0";
        let findings = lint_template_text("chat_template.jinja", bad);
        let codes: Vec<&str> = findings.iter().map(|f| f.code).collect();
        assert!(codes.contains(&"jinja_sandbox_pattern"));
        assert!(codes.contains(&"bidi_control_character"));
        assert!(codes.contains(&"nul_byte_in_template"));
    }
}
