//! Sparse 2048-dim hash embeddings using `jieba-rs`, exact parity with legacy `meapet/memory/db.py`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use jieba_rs::Jieba;

/// Sparse embedding dimension (locked compatibility contract with Schema v5/v6).
pub const VECTOR_DIM: usize = 2048;

static JIEBA: OnceLock<Jieba> = OnceLock::new();

pub fn jieba() -> &'static Jieba {
    JIEBA.get_or_init(Jieba::new)
}

/// Exact legacy rolling hash:
/// `h = (h * 31 + ch as u32) & 0xFFFF_FFFF; idx = h % 2048`.
pub fn token_hash(token: &str) -> usize {
    let mut h: u32 = 0;
    for ch in token.chars() {
        h = h.wrapping_mul(31).wrapping_add(ch as u32);
    }
    (h as usize) % VECTOR_DIM
}

/// Computes a sorted, L2-normalized sparse embedding:
/// - `jieba-rs` word tokens receive weight `1.0`
/// - Every non-whitespace Unicode scalar receives weight `0.5`
pub fn compute_embedding(text: &str) -> Vec<(usize, f64)> {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return Vec::new();
    }

    let mut freq: BTreeMap<usize, f64> = BTreeMap::new();
    for word in jieba().cut(cleaned, false) {
        let w = word.trim();
        if w.is_empty() {
            continue;
        }
        let idx = token_hash(w);
        *freq.entry(idx).or_insert(0.0) += 1.0;
    }

    let mut ch_buf = [0u8; 4];
    for ch in cleaned.chars() {
        if !ch.is_whitespace() {
            let s = ch.encode_utf8(&mut ch_buf);
            let idx = token_hash(s);
            *freq.entry(idx).or_insert(0.0) += 0.5;
        }
    }

    if freq.is_empty() {
        return Vec::new();
    }

    let norm = freq.values().map(|v| v * v).sum::<f64>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return Vec::new();
    }

    freq.into_iter().map(|(k, v)| (k, v / norm)).collect()
}

/// Cosine similarity between two sorted sparse L2-normalized vectors.
pub fn cosine_similarity_sparse(a: &[(usize, f64)], b: &[(usize, f64)]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j) = (0usize, 0usize);
    let mut dot = 0.0f64;
    while i < a.len() && j < b.len() {
        match a[i].0.cmp(&b[j].0) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                dot += a[i].1 * b[j].1;
                i += 1;
                j += 1;
            }
        }
    }
    dot
}

/// Hybrid retrieval ranking score matching `meapet/memory/db.py::_hybrid_score`.
pub fn hybrid_score(sim: f64, importance: i64, days_since_recall: f64, decay_factor: f64) -> f64 {
    let recency = (1.0 - days_since_recall * 0.02).max(0.3);
    sim * (importance as f64 / 5.0) * decay_factor * recency + (importance as f64) * 0.01
}

/// Contradiction guard matching legacy `MeaMemory._has_contradiction`.
pub fn has_contradiction(text_a: &str, text_b: &str) -> bool {
    const NEGATION_BASES: &[&str] = &["喜欢", "讨厌", "想要", "想", "会", "能", "可以", "愿意"];

    let a_lower = text_a.trim().to_lowercase();
    let b_lower = text_b.trim().to_lowercase();
    let toks_a: Vec<&str> = jieba().cut(&a_lower, false);
    let toks_b: Vec<&str> = jieba().cut(&b_lower, false);

    let has_not_a = toks_a.contains(&"不");
    let has_not_b = toks_b.contains(&"不");

    for &base in NEGATION_BASES {
        let a_has = toks_a.contains(&base);
        let b_has = toks_b.contains(&base);
        let a_pos = a_has && !has_not_a;
        let b_pos = b_has && !has_not_b;
        let a_neg = a_has && has_not_a;
        let b_neg = b_has && has_not_b;
        if (a_pos && b_neg) || (b_pos && a_neg) {
            return true;
        }
    }

    (toks_a.contains(&"喜欢") && toks_b.contains(&"讨厌"))
        || (toks_b.contains(&"喜欢") && toks_a.contains(&"讨厌"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_hash_matches_python_32bit_formula() {
        // Verify exact Python formula:
        // h = 0; for c in token: h = (h * 31 + ord(c)) & 0xFFFFFFFF; h % 2048
        let expected_abc = {
            let mut h = 0u64;
            for c in "abc".chars() {
                h = (h * 31 + c as u64) & 0xFFFF_FFFF;
            }
            (h % 2048) as usize
        };
        assert_eq!(token_hash("abc"), expected_abc);

        let expected_zh = {
            let mut h = 0u64;
            for c in "梅尔喜欢抹茶".chars() {
                h = (h * 31 + c as u64) & 0xFFFF_FFFF;
            }
            (h % 2048) as usize
        };
        assert_eq!(token_hash("梅尔喜欢抹茶"), expected_zh);
    }

    #[test]
    fn sparse_embedding_is_unit_normalized_and_ranks_relevant_higher() {
        let q = compute_embedding("主人最喜欢喝抹茶拿铁");
        assert!(!q.is_empty());
        let norm_sq: f64 = q.iter().map(|(_, v)| v * v).sum();
        assert!((norm_sq - 1.0).abs() < 1e-6);

        let relevant = compute_embedding("主人喜欢喝冰抹茶拿铁和咖啡");
        let unrelated = compute_embedding("今天下午要修复编译器的链接脚本");
        let sim_rel = cosine_similarity_sparse(&q, &relevant);
        let sim_unrel = cosine_similarity_sparse(&q, &unrelated);
        assert!(sim_rel > sim_unrel);
        assert!(sim_rel > 0.4);
    }

    #[test]
    fn contradiction_detection_guards_negations_and_antonyms() {
        assert!(has_contradiction("我喜欢草莓", "我不喜欢草莓"));
        assert!(has_contradiction("我喜欢下雨天", "我讨厌下雨天"));
        assert!(!has_contradiction("我喜欢草莓", "我喜欢蓝莓"));
    }
}
