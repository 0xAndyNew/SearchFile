use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::model::{FrecencyMap, now_unix_secs};

pub struct FuzzyScorer {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for FuzzyScorer {
    fn default() -> Self {
        Self::new()
    }
}

impl FuzzyScorer {
    pub fn new() -> Self {
        let mut cfg = Config::DEFAULT;
        cfg.prefer_prefix = true;
        Self {
            matcher: Matcher::new(cfg),
            buf: Vec::with_capacity(256),
        }
    }

    /// Score a candidate's Vietnamese-folded lowercase string against a folded query.
    /// Returns `None` if there is no match.
    pub fn score_folded(&mut self, folded_query: &str, folded_candidate: &str) -> Option<i64> {
        if folded_query.is_empty() {
            return Some(100);
        }
        if folded_candidate.is_empty() {
            return None;
        }
        // Fast exact / prefix / substring checks for crisp Spotlight-like ordering
        if folded_candidate == folded_query {
            return Some(10_000);
        }
        if folded_candidate.starts_with(folded_query) {
            let len_penalty = (folded_candidate.len().saturating_sub(folded_query.len())) as i64;
            return Some(8_000 - len_penalty.min(1_500) * 5);
        }
        if let Some(pos) = folded_candidate.find(folded_query) {
            let word_bonus = if pos == 0
                || folded_candidate
                    .as_bytes()
                    .get(pos.saturating_sub(1))
                    .is_some_and(|&b| matches!(b, b' ' | b'_' | b'-' | b'.' | b'\\' | b'/'))
            {
                1_200
            } else {
                0
            };
            let pos_penalty = (pos as i64).min(200) * 8;
            let len_penalty = (folded_candidate.len() as i64).min(300) * 2;
            return Some(5_000 + word_bonus - pos_penalty - len_penalty);
        }

        // Fall back to fuzzy matching via nucleo-matcher (skip very short 1-char fuzzy noise)
        if folded_query.chars().count() < 2 {
            return None;
        }
        let pattern = Pattern::new(
            folded_query,
            CaseMatching::Ignore,
            Normalization::Never,
            AtomKind::Fuzzy,
        );
        self.buf.clear();
        let hay = Utf32Str::new(folded_candidate, &mut self.buf);
        let s = pattern.score(hay, &mut self.matcher)? as i64;
        Some(1_000 + s.min(3_500))
    }

    /// Score against both the folded candidate and original text (gives tiny boost for exact diacritics).
    pub fn score_with_original(
        &mut self,
        orig_query: &str,
        folded_query: &str,
        orig_candidate: &str,
        folded_candidate: &str,
    ) -> Option<i64> {
        let mut s = self.score_folded(folded_query, folded_candidate)?;
        let oq = orig_query.to_lowercase();
        let oc = orig_candidate.to_lowercase();
        if oc == oq {
            s += 500;
        } else if oc.starts_with(&oq) {
            s += 250;
        } else if oc.contains(&oq) {
            s += 100;
        }
        Some(s)
    }
}

pub fn frecency_boost(map: &FrecencyMap, id: &str) -> i64 {
    let Some(rec) = map.get(id) else {
        return 0;
    };
    let age_secs = (now_unix_secs() - rec.last_used_ts).max(0);
    let recency_weight = if age_secs < 3_600 {
        4.0
    } else if age_secs < 86_400 {
        3.0
    } else if age_secs < 86_400 * 7 {
        2.0
    } else if age_secs < 86_400 * 30 {
        1.2
    } else {
        0.5
    };
    ((rec.count as f64) * 350.0 * recency_weight).min(12_000.0) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::UsageRecord;

    #[test]
    fn ranking_order() {
        let mut scorer = FuzzyScorer::new();
        let exact = scorer.score_folded("report", "report").unwrap();
        let prefix = scorer.score_folded("report", "report_2026.docx").unwrap();
        let substr = scorer.score_folded("report", "final_report_2026.docx").unwrap();
        let fuzzy = scorer.score_folded("rpt", "report_2026.docx").unwrap();
        assert!(exact > prefix);
        assert!(prefix > substr);
        assert!(substr > fuzzy);
    }

    #[test]
    fn frecency_increases_score() {
        let mut map = FrecencyMap::new();
        map.insert(
            "app:notepad".into(),
            UsageRecord {
                count: 5,
                last_used_ts: now_unix_secs(),
            },
        );
        assert!(frecency_boost(&map, "app:notepad") > frecency_boost(&map, "app:other"));
    }
}
