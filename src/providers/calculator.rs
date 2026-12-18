use std::time::{Duration, Instant};

use crate::model::{ItemKind, SearchResult};

struct TimeoutInterrupt {
    deadline: Instant,
}

impl fend_core::Interrupt for TimeoutInterrupt {
    fn should_interrupt(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

/// Evaluate math expressions and unit conversions using `fend-core`.
/// Only fires when the input looks like an actual calculation (not plain words or bare numbers).
pub fn evaluate(query: &str) -> Option<SearchResult> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return None;
    }

    let expr = trimmed.strip_prefix('=').unwrap_or(trimmed).trim();
    let forced = trimmed.starts_with('=');
    if expr.is_empty() {
        return None;
    }

    if !forced && !looks_like_calculation(expr) {
        return None;
    }

    let mut ctx = fend_core::Context::new();
    let interrupt = TimeoutInterrupt {
        deadline: Instant::now() + Duration::from_millis(50),
    };
    let result = fend_core::evaluate_with_interrupt(expr, &mut ctx, &interrupt).ok()?;
    let main = result.get_main_result().trim().to_string();
    if main.is_empty() || main == expr || main.starts_with("fn ") || main.contains('\n') {
        return None;
    }
    // Avoid trivial echo like `100` -> `100`
    if main.replace(' ', "") == expr.replace(' ', "") {
        return None;
    }

    Some(SearchResult {
        id: format!("calc:{expr}"),
        kind: ItemKind::Calculator,
        title: main.clone(),
        subtitle: format!("{expr} = {main}  •  Enter để sao chép"),
        target: main,
        snippet: Some(format!("Biểu thức: {expr}")),
        score: ItemKind::Calculator.priority_boost(),
        size_bytes: None,
        modified_ts: None,
        is_uwp: false,
        requires_confirm: false,
    })
}

fn looks_like_calculation(expr: &str) -> bool {
    let lower = expr.to_ascii_lowercase();
    let has_digit = expr.chars().any(|c| c.is_ascii_digit());
    if !has_digit {
        return false;
    }
    // Avoid triggering on Windows paths or URLs or filenames with dots
    if lower.contains(":\\") || lower.contains("http://") || lower.contains("https://") {
        return false;
    }
    let has_operator = expr
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '^' | '%' | '(' | ')'));
    let has_conversion = lower.contains(" to ") || lower.contains(" in ") || lower.contains(" of ");
    let has_base = lower.starts_with("0x") || lower.starts_with("0b") || lower.starts_with("0o");
    let has_func = ["sqrt(", "sin(", "cos(", "tan(", "log(", "ln(", "abs("]
        .iter()
        .any(|f| lower.contains(f));
    has_operator || has_conversion || has_base || has_func
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_math_and_units() {
        let r = evaluate("(15 + 25) * 3").unwrap();
        assert_eq!(r.title, "120");

        let r = evaluate("20% of 500").unwrap();
        assert_eq!(r.title, "100");

        let r = evaluate("10 km to miles").unwrap();
        assert!(r.title.contains("6.21"));

        let r = evaluate("0xff to decimal").unwrap();
        assert_eq!(r.title, "255");
    }

    #[test]
    fn ignores_non_calculations() {
        assert!(evaluate("report").is_none());
        assert!(evaluate("12345").is_none());
        assert!(evaluate(r"C:\Users\Hieudx2").is_none());
        assert!(evaluate("báo cáo 2026").is_none());
    }
}
