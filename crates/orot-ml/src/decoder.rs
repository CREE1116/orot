//! 오롯(Orot) 통합 비신경망 확률 디코더 (Rust `Advisor` 구현체).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use crate::hangul::{adjacent_keys, choseong_to_keys, keys_to_hangul, shift_pair, ALL_KO_KEYS};
use crate::personal::PersonalModel;
use crate::types::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, PrevWord, ScoreBreakdown,
    Suggestion, SuggestionReason,
};

pub struct OrotAdvisor {
    beta_key: f32,
    beta_syll: f32,

    // 1. 언어별 독립 키 4-gram LM
    ko_grams: HashMap<String, f32>,
    en_grams: HashMap<String, f32>,
    ko_ctx: HashMap<String, f32>,
    en_ctx: HashMap<String, f32>,

    // 2. 한글 음절 유니그램/바이그램 LM
    syll_uni: HashMap<char, f32>,
    syll_bi: HashMap<(char, char), f32>,
    syll_ctx: HashMap<char, f32>,
    syll_uni_total: f32,

    // 3. 어휘 로그 확률 & 닫힌 집합
    ko_word_logp: HashMap<String, f32>,
    en_word_logp: HashMap<String, f32>,
    ko_suffixes: HashSet<String>,
    choseong_keys: HashMap<String, String>,

    // 4. 물리적 오타 채널 로그 확률
    op_logp: HashMap<String, f32>,
    adj_sub_logp: HashMap<(u8, u8), f32>,

    // 5. 온라인 개인화 v2
    personal: PersonalModel,

    // 6. 하이퍼파라미터 (Dev 검증값)
    mid_margin: f32,
    switch_penalty: f32,
    seg_penalty: f32,
    pure_switch_margin: f32,
    mix_margin: f32,
    context_weight: f32,
    tier1_min_avg_syll: f32,
    tier1_min_gap: f32,
    tier2_oov_guard: f32,
    tier2_anomaly_syll: f32,
    tier2_margin: f32,
    tier2_shift_margin: f32,
}

impl OrotAdvisor {
    /// `models/orot_v1.dat` 포맷에서 모델을 로드한다.
    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let file = File::open(path)?;
        Self::load_from_reader(BufReader::new(file))
    }

    pub fn load_from_reader<R: BufRead>(reader: R) -> io::Result<Self> {
        let mut beta_key = 30.0f32;
        let mut beta_syll = 15.0f32;
        let mut ko_grams = HashMap::with_capacity(35_000);
        let mut en_grams = HashMap::with_capacity(48_000);
        let mut ko_ctx: HashMap<String, f32> = HashMap::with_capacity(12_000);
        let mut en_ctx: HashMap<String, f32> = HashMap::with_capacity(15_000);
        let mut syll_uni = HashMap::with_capacity(2_000);
        let mut syll_bi = HashMap::with_capacity(28_000);
        let mut syll_ctx: HashMap<char, f32> = HashMap::with_capacity(2_000);
        let mut ko_word_logp = HashMap::with_capacity(48_000);
        let mut en_word_logp = HashMap::with_capacity(48_000);
        let mut ko_suffixes = HashSet::with_capacity(128);
        let mut choseong_keys = HashMap::with_capacity(32);
        let mut op_logp = HashMap::with_capacity(16);
        let mut adj_sub_logp = HashMap::with_capacity(256);

        let mut section = String::new();

        for line_res in reader.lines() {
            let line = line_res?;
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line;
                continue;
            }
            match section.as_str() {
                "[META]" => {
                    if let Some((k, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            match k {
                                "beta_key" => beta_key = val,
                                "beta_syll" => beta_syll = val,
                                _ => {}
                            }
                        }
                    }
                }
                "[KO_GRAM]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let ctx = g[..g.len() - 1].to_string();
                            *ko_ctx.entry(ctx).or_insert(0.0) += val;
                            ko_grams.insert(g.to_string(), val);
                        }
                    }
                }
                "[EN_GRAM]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let ctx = g[..g.len() - 1].to_string();
                            *en_ctx.entry(ctx).or_insert(0.0) += val;
                            en_grams.insert(g.to_string(), val);
                        }
                    }
                }
                "[SYLL_UNI]" => {
                    if let Some((s, v)) = line.split_once('\t') {
                        if let (Some(ch), Ok(val)) = (s.chars().next(), v.parse::<f32>()) {
                            syll_uni.insert(ch, val);
                        }
                    }
                }
                "[SYLL_BI]" => {
                    if let Some((bg, v)) = line.split_once('\t') {
                        let mut it = bg.chars();
                        if let (Some(c1), Some(c2), Ok(val)) = (it.next(), it.next(), v.parse::<f32>()) {
                            syll_bi.insert((c1, c2), val);
                            *syll_ctx.entry(c1).or_insert(0.0) += val;
                        }
                    }
                }
                "[KO_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            ko_word_logp.insert(w.to_string(), val);
                        }
                    }
                }
                "[EN_WORD]" => {
                    if let Some((w, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            en_word_logp.insert(w.to_string(), val);
                        }
                    }
                }
                "[KO_SUFFIX]" => {
                    ko_suffixes.insert(line);
                }
                "[CHOSEONG]" => {
                    let k = choseong_to_keys(&line);
                    choseong_keys.insert(k, line);
                }
                "[OP_LOGP]" => {
                    if let Some((op, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            op_logp.insert(op.to_string(), val);
                        }
                    }
                }
                "[ADJ_SUB]" => {
                    if let Some((pair, v)) = line.split_once('\t') {
                        let b = pair.as_bytes();
                        if b.len() == 3 && b[1] == b'>' {
                            if let Ok(val) = v.parse::<f32>() {
                                adj_sub_logp.insert((b[0], b[2]), val);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let syll_uni_total: f32 = syll_uni.values().sum();

        Ok(Self {
            beta_key,
            beta_syll,
            ko_grams,
            en_grams,
            ko_ctx,
            en_ctx,
            syll_uni,
            syll_bi,
            syll_ctx,
            syll_uni_total,
            ko_word_logp,
            en_word_logp,
            ko_suffixes,
            choseong_keys,
            op_logp,
            adj_sub_logp,
            personal: PersonalModel::default(),
            mid_margin: 8.5,
            switch_penalty: -3.8,
            seg_penalty: -0.6,
            pure_switch_margin: 2.0,
            mix_margin: 2.0,
            context_weight: 2.2,
            tier1_min_avg_syll: -5.6,
            tier1_min_gap: 1.2,
            tier2_oov_guard: -13.0,
            tier2_anomaly_syll: -7.8,
            tier2_margin: 6.0,
            tier2_shift_margin: 4.0,
        })
    }

    fn op_lp(&self, op: &str) -> f32 {
        self.op_logp.get(op).copied().unwrap_or(-7.0)
    }

    fn key_prob(&self, seq: &str, idx: usize, is_ko: bool) -> f32 {
        let mut p = 1.0f32 / 28.0;
        let (g_map, c_map) = if is_ko {
            (&self.ko_grams, &self.ko_ctx)
        } else {
            (&self.en_grams, &self.en_ctx)
        };
        let beta = self.beta_key;
        for n in 1..=4 {
            if idx + 1 < n {
                break;
            }
            let start = idx + 1 - n;
            let gram = &seq[start..=idx];
            let ctx = &seq[start..idx];
            let c_g = g_map.get(gram).copied().unwrap_or(0.0);
            let c_c = c_map.get(ctx).copied().unwrap_or(0.0);
            p = (c_g + beta * p) / (c_c + beta);
        }
        p
    }

    fn key_logp(&self, keys: &str, is_ko: bool, at_start: bool, at_end: bool) -> f32 {
        let mut seq = String::with_capacity(keys.len() + 2);
        if at_start {
            seq.push('^');
        }
        for b in keys.bytes() {
            seq.push((b.to_ascii_lowercase()) as char);
        }
        if at_end {
            seq.push('$');
        }
        let start_i = if at_start { 1 } else { 0 };
        let mut total = 0.0f32;
        for i in start_i..seq.len() {
            total += self.key_prob(&seq, i, is_ko).ln();
        }
        total
    }

    fn syll_logp_stats(&self, word: &str) -> (f32, f32, f32) {
        let mut seq = Vec::with_capacity(word.chars().count() + 2);
        seq.push('^');
        seq.extend(word.chars());
        seq.push('$');
        let beta = self.beta_syll;
        let uni_tot = self.syll_uni_total + 2500.0;
        let mut total = 0.0f32;
        let mut min_lp = 0.0f32;
        let steps = (seq.len() - 1).max(1);
        for i in 1..seq.len() {
            let s = seq[i];
            let prev = seq[i - 1];
            let p_uni = (self.syll_uni.get(&s).copied().unwrap_or(0.0) + 0.5) / uni_tot;
            let c_bi = self.syll_bi.get(&(prev, s)).copied().unwrap_or(0.0);
            let c_ctx = self.syll_ctx.get(&prev).copied().unwrap_or(0.0);
            let lp = ((c_bi + beta * p_uni) / (c_ctx + beta)).ln();
            total += lp;
            if i + 1 < seq.len() && lp < min_lp {
                min_lp = lp;
            }
        }
        (total, total / steps as f32, min_lp)
    }

    fn context_bias(&self, prev_words: &[PrevWord], app_profile: AppProfile) -> f32 {
        let mut bias = 0.0f32;
        if !prev_words.is_empty() {
            let mut decay = 1.0f32;
            let mut w_sum = 0.0f32;
            let start = prev_words.len().saturating_sub(4);
            for pw in prev_words[start..].iter().rev() {
                bias += match pw.mode {
                    Mode::Korean => decay,
                    Mode::English => -decay,
                };
                w_sum += decay;
                decay *= 0.55;
            }
            bias = (bias / w_sum.max(1e-6)) * self.context_weight;
        }
        if app_profile == AppProfile::Terminal {
            bias -= 1.2;
        }
        bias
    }

    fn has_vowel(s: &str) -> bool {
        s.bytes().any(|b| matches!(b.to_ascii_lowercase(), b'a' | b'e' | b'i' | b'o' | b'u'))
    }

    fn is_all_upper(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase())
    }

    fn en_segment_score(&self, piece: &str, is_start: bool, is_end: bool) -> Option<f32> {
        let is_whole = is_start && is_end;
        if !is_whole && piece.len() < 3 && !(Self::is_all_upper(piece) && piece.len() >= 2) {
            return None;
        }
        let low = piece.to_ascii_lowercase();
        let lp = self.key_logp(piece, false, is_start, is_end);
        if let Some(&w_lp) = self.en_word_logp.get(&low) {
            if w_lp > -11.5 {
                if !is_whole && piece.len() <= 3 {
                    let ko_lp = self.key_logp(piece, true, is_start, is_end);
                    if lp <= ko_lp {
                        return None;
                    }
                }
                let bonus = (3.5 + 0.25 * w_lp).max(0.5);
                return Some(lp + bonus);
            }
        }
        if Self::is_all_upper(piece) && piece.len() >= 2 {
            return Some(lp + 3.2);
        }
        if is_whole {
            return Some(lp);
        }
        if piece.len() >= 3 && Self::has_vowel(&low) {
            let ko_lp = self.key_logp(piece, true, is_start, is_end);
            if lp - ko_lp > 2.0 {
                return Some(lp - 1.0);
            }
        }
        None
    }

    fn ko_segment_score(&self, piece: &str, is_start: bool, is_end: bool) -> Option<(f32, String, bool)> {
        let is_whole = is_start && is_end;
        let low = piece.to_ascii_lowercase();

        if is_whole {
            if let Some(slang) = self.choseong_keys.get(&low) {
                let lp = self.key_logp(piece, true, true, true);
                return Some((lp + 4.0, slang.clone(), true));
            }
        }

        let (text, violations) = keys_to_hangul(piece);
        if !violations.is_empty() {
            return None;
        }

        let mut lp = self.key_logp(piece, true, is_start, is_end);

        if is_whole {
            if let Some(&w_lp) = self.ko_word_logp.get(&text) {
                let bonus = (2.8 + 0.18 * w_lp).max(0.3);
                lp += bonus;
            }
            if self.ko_suffixes.contains(&text)
                && piece.len() <= 3
                && !matches!(text.as_str(), "이" | "가" | "아" | "네" | "오" | "도")
            {
                lp -= 2.5;
            }
            return Some((lp, text, false));
        }

        if is_end && self.ko_suffixes.contains(&text) {
            return Some((lp + 3.5, text, false));
        }
        if text.chars().count() >= 2 {
            if let Some(&w_lp) = self.ko_word_logp.get(&text) {
                if w_lp > -12.0 {
                    let bonus = (2.5 + 0.18 * w_lp).max(0.5);
                    return Some((lp + bonus, text, false));
                }
            }
        }
        None
    }

    fn ko_word_lm(&self, text: &str) -> (f32, f32, f32, f32) {
        let (s_tot, s_avg, s_min) = self.syll_logp_stats(text);
        if let Some(&w_lp) = self.ko_word_logp.get(text) {
            let lex = (5.0 + 0.32 * w_lp).max(0.5);
            (s_tot + lex, s_avg, s_min, lex)
        } else {
            (s_tot, s_avg, s_min, 0.0)
        }
    }

    fn generate_tier1_candidates(&self, keys: &str, violations: &[usize]) -> Vec<(String, &'static str, f32)> {
        let kb = keys.as_bytes();
        let n = kb.len();
        let mut win = vec![false; n];
        for &v in violations {
            let lo = v.saturating_sub(2);
            let hi = (v + 2).min(n.saturating_sub(1));
            for idx in lo..=hi {
                win[idx] = true;
            }
        }

        let mut seen: HashMap<String, (&'static str, f32)> = HashMap::with_capacity(256);
        let mut add = |ck: String, op: &'static str, ch_lp: f32| {
            if ck.is_empty() || ck == keys {
                return;
            }
            seen.entry(ck)
                .and_modify(|e| {
                    if ch_lp > e.1 {
                        *e = (op, ch_lp);
                    }
                })
                .or_insert((op, ch_lp));
        };

        let mut buf = Vec::with_capacity(n + 1);
        for i in 0..n {
            if !win[i] {
                continue;
            }
            // 1) double_tap / insert_1key
            buf.clear();
            buf.extend_from_slice(&kb[..i]);
            buf.extend_from_slice(&kb[i + 1..]);
            let is_dtap = (i > 0 && kb[i] == kb[i - 1]) || (i + 1 < n && kb[i] == kb[i + 1]);
            let (op, lp) = if is_dtap {
                ("double_tap", self.op_lp("double_tap"))
            } else {
                ("insert_1key", self.op_lp("insert_1key"))
            };
            add(String::from_utf8(buf.clone()).unwrap(), op, lp);

            // 2) transposition
            if i + 1 < n && kb[i] != kb[i + 1] {
                buf.clear();
                buf.extend_from_slice(kb);
                buf.swap(i, i + 1);
                add(
                    String::from_utf8(buf.clone()).unwrap(),
                    "transposition",
                    self.op_lp("transposition"),
                );
            }

            // 3) shift toggle
            if let Some(sp) = shift_pair(kb[i]) {
                buf.clear();
                buf.extend_from_slice(kb);
                buf[i] = sp;
                let op = if kb[i].is_ascii_lowercase() { "shift_miss" } else { "shift_extra" };
                add(String::from_utf8(buf.clone()).unwrap(), op, self.op_lp(op));
            }

            // 4) adjacent_sub
            let base_k = kb[i].to_ascii_lowercase();
            let adj_base = self.op_lp("adjacent_sub");
            for &nbr in adjacent_keys(base_k) {
                buf.clear();
                buf.extend_from_slice(kb);
                buf[i] = nbr;
                let sub_lp = adj_base + self.adj_sub_logp.get(&(nbr, base_k)).copied().unwrap_or(-2.2);
                add(String::from_utf8(buf.clone()).unwrap(), "adjacent_sub", sub_lp);
            }

            // 5) delete_1key (insert 1 key around violation)
            let del_lp = self.op_lp("delete_1key") - 3.2;
            for &ins_pos in &[i, i + 1] {
                for &ch in ALL_KO_KEYS {
                    buf.clear();
                    buf.extend_from_slice(&kb[..ins_pos]);
                    buf.push(ch);
                    buf.extend_from_slice(&kb[ins_pos..]);
                    add(String::from_utf8(buf.clone()).unwrap(), "delete_1key", del_lp);
                }
            }
        }

        seen.into_iter().map(|(k, (op, lp))| (k, op, lp)).collect()
    }

    fn generate_tier2_candidates(&self, keys: &str, shift_only: bool) -> Vec<(String, &'static str, f32)> {
        let kb = keys.as_bytes();
        let n = kb.len();
        let mut seen: HashMap<String, (&'static str, f32)> = HashMap::with_capacity(if shift_only { 16 } else { 256 });
        let mut add = |ck: String, op: &'static str, ch_lp: f32| {
            if ck.is_empty() || ck == keys {
                return;
            }
            seen.entry(ck)
                .and_modify(|e| {
                    if ch_lp > e.1 {
                        *e = (op, ch_lp);
                    }
                })
                .or_insert((op, ch_lp));
        };

        let mut buf = Vec::with_capacity(n + 1);
        for i in 0..n {
            if let Some(sp) = shift_pair(kb[i]) {
                buf.clear();
                buf.extend_from_slice(kb);
                buf[i] = sp;
                let op = if kb[i].is_ascii_lowercase() { "shift_miss" } else { "shift_extra" };
                add(String::from_utf8(buf.clone()).unwrap(), op, self.op_lp(op));
            }
        }
        if shift_only {
            return seen.into_iter().map(|(k, (op, lp))| (k, op, lp)).collect();
        }

        let adj_base = self.op_lp("adjacent_sub");
        let del_lp = self.op_lp("delete_1key") - 3.2;
        for i in 0..n {
            if i + 1 < n && kb[i] != kb[i + 1] {
                buf.clear();
                buf.extend_from_slice(kb);
                buf.swap(i, i + 1);
                add(
                    String::from_utf8(buf.clone()).unwrap(),
                    "transposition",
                    self.op_lp("transposition"),
                );
            }

            let base_k = kb[i].to_ascii_lowercase();
            for &nbr in adjacent_keys(base_k) {
                buf.clear();
                buf.extend_from_slice(kb);
                buf[i] = nbr;
                let sub_lp = adj_base + self.adj_sub_logp.get(&(nbr, base_k)).copied().unwrap_or(-2.2);
                add(String::from_utf8(buf.clone()).unwrap(), "adjacent_sub", sub_lp);
            }

            if (i > 0 && kb[i] == kb[i - 1]) || (i + 1 < n && kb[i] == kb[i + 1]) {
                buf.clear();
                buf.extend_from_slice(&kb[..i]);
                buf.extend_from_slice(&kb[i + 1..]);
                add(
                    String::from_utf8(buf.clone()).unwrap(),
                    "double_tap",
                    self.op_lp("double_tap"),
                );
            }

            if n >= 5 {
                for &ch in ALL_KO_KEYS {
                    buf.clear();
                    buf.extend_from_slice(&kb[..i]);
                    buf.push(ch);
                    buf.extend_from_slice(&kb[i..]);
                    add(String::from_utf8(buf.clone()).unwrap(), "delete_1key", del_lp);
                }
            }
        }
        if n >= 5 {
            for &ch in ALL_KO_KEYS {
                buf.clear();
                buf.extend_from_slice(kb);
                buf.push(ch);
                add(String::from_utf8(buf.clone()).unwrap(), "delete_1key", del_lp);
            }
        }

        seen.into_iter().map(|(k, (op, lp))| (k, op, lp)).collect()
    }

    fn try_typo_correction(&self, keys: &str, ko_text: &str, violations: &[usize]) -> Option<Suggestion> {
        if keys.len() < 3 {
            return None;
        }

        // --- Tier 1: 조합이 깨진 입력 ---
        if !violations.is_empty() {
            if self.choseong_keys.contains_key(&keys.to_ascii_lowercase()) {
                return None;
            }
            let cands = self.generate_tier1_candidates(keys, violations);
            let mut scored: Vec<(f32, String, &'static str, f32, f32, f32)> = Vec::new();
            for (ck, op, ch_lp) in cands {
                let (ctext, cviol) = keys_to_hangul(&ck);
                if !cviol.is_empty() || ctext.is_empty() {
                    continue;
                }
                let (lm, s_avg, s_min, lex) = self.ko_word_lm(&ctext);
                if lex == 0.0 && (s_avg < self.tier1_min_avg_syll || s_min < -8.2) {
                    continue;
                }
                if lex > 0.0 && s_avg < self.tier1_min_avg_syll - 1.2 {
                    continue;
                }
                let norm_score = ch_lp + (s_avg * 2.5) + lex;
                scored.push((norm_score, ctext, op, ch_lp, lm, lex));
            }
            if scored.is_empty() {
                return None;
            }
            scored.sort_by(|a, b| b.0.total_cmp(&a.0));
            let best = &scored[0];
            let second = scored[1..].iter().find(|s| s.1 != best.1);
            if let Some(sec) = second {
                if (best.0 - sec.0) < self.tier1_min_gap && !(best.5 > 1.5 && sec.5 == 0.0) {
                    return None;
                }
            }
            return Some(Suggestion {
                text: best.1.clone(),
                mode: Mode::Korean,
                reason: SuggestionReason::TypoCorrection,
                score: best.0,
                breakdown: ScoreBreakdown {
                    lm_score: best.4,
                    channel_score: best.3,
                    lexical_score: best.5,
                    detail: format!("Tier1({})", best.2),
                    ..Default::default()
                },
            });
        }

        // --- Tier 2: 정상 완성형 조합 입력 (초보수적) ---
        if let Some(&w_lp) = self.ko_word_logp.get(ko_text) {
            if w_lp > self.tier2_oov_guard {
                return None;
            }
        }

        let (orig_lm, _, orig_min, orig_lex) = self.ko_word_lm(ko_text);
        let shift_only = orig_min >= self.tier2_anomaly_syll;
        let cands = self.generate_tier2_candidates(keys, shift_only);
        if cands.is_empty() {
            return None;
        }

        let orig_len = ko_text.chars().count();
        let none_lp = self.op_lp("none");
        let orig_total = none_lp + orig_lm;

        let mut best2: Option<(f32, String, &'static str, f32, f32, f32, bool)> = None;
        for (ck, op, ch_lp) in cands {
            let (ctext, cviol) = keys_to_hangul(&ck);
            if !cviol.is_empty() || ctext.is_empty() || ctext == ko_text {
                continue;
            }
            if ctext.chars().count() < orig_len {
                continue;
            }
            let in_vocab = self
                .ko_word_logp
                .get(&ctext)
                .copied()
                .map_or(false, |v| v >= -12.0);
            let (lm, _, c_min, lex) = self.ko_word_lm(&ctext);
            let syll_gain = (lm - lex) - (orig_lm - orig_lex);

            if in_vocab {
                let min_gain = if op == "shift_miss" { 1.8 } else { 3.0 };
                if syll_gain < min_gain {
                    continue;
                }
            } else if op == "shift_miss" {
                if !(orig_min < -7.2 && c_min > -6.5 && syll_gain > 4.2) {
                    continue;
                }
            } else if op == "transposition" {
                if !(orig_min < -8.0 && c_min > -6.0 && syll_gain > 5.8) {
                    continue;
                }
            } else {
                continue;
            }

            let tot = ch_lp + lm;
            if best2.as_ref().map_or(true, |b| tot > b.0) {
                best2 = Some((tot, ctext, op, ch_lp, lm, lex, in_vocab));
            }
        }

        if let Some((tot, ctext, op, ch_lp, lm, lex, in_vocab)) = best2 {
            let margin = tot - orig_total;
            let req = if in_vocab {
                if op == "shift_miss" {
                    self.tier2_shift_margin
                } else {
                    self.tier2_margin
                }
            } else if op == "shift_miss" {
                0.0
            } else {
                1.0
            };
            if margin > req {
                return Some(Suggestion {
                    text: ctext,
                    mode: Mode::Korean,
                    reason: SuggestionReason::TypoCorrection,
                    score: margin,
                    breakdown: ScoreBreakdown {
                        lm_score: lm - orig_lm,
                        channel_score: ch_lp - none_lp,
                        lexical_score: lex - orig_lex,
                        detail: format!("Tier2({}{})", op, if in_vocab { "" } else { ",oov-syll" }),
                        ..Default::default()
                    },
                });
            }
        }
        None
    }

    fn keys_to_string(keys: &[KeyStroke]) -> Option<String> {
        if keys.is_empty() {
            return None;
        }
        let mut s = String::with_capacity(keys.len());
        for &ks in keys {
            let ch = ks.to_char();
            if !ch.is_ascii_alphabetic() {
                return None;
            }
            s.push(ch);
        }
        Some(s)
    }
}

impl Advisor for OrotAdvisor {
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        // 단어 입력 중: 오타 교정은 수행하지 않고, 3키 이상에서 초고확신 한/영 전환만 제안.
        if ctx.keys.len() < 3 || ctx.manual_switch {
            return None;
        }
        let keys = Self::keys_to_string(ctx.keys)?;
        let ko_lp = self.key_logp(&keys, true, true, false);
        let en_lp = self.key_logp(&keys, false, true, false);
        let ctx_b = self.context_bias(ctx.prev_words, ctx.app_profile);
        let p_bias = self.personal.word_bias(&keys);
        let diff = (ko_lp - en_lp) + ctx_b + p_bias; // >0 KO, <0 EN

        match ctx.mode {
            Mode::Korean => {
                if diff < -self.mid_margin {
                    return Some(Suggestion {
                        text: keys,
                        mode: Mode::English,
                        reason: SuggestionReason::AutoLangSwitch,
                        score: -diff,
                        breakdown: ScoreBreakdown {
                            lm_score: en_lp - ko_lp,
                            context_score: -ctx_b,
                            personal_score: -p_bias,
                            detail: "on_key(KO->EN)".to_string(),
                            ..Default::default()
                        },
                    });
                }
            }
            Mode::English => {
                if diff > self.mid_margin {
                    let (ko_text, viol) = keys_to_hangul(&keys);
                    if viol.is_empty() {
                        return Some(Suggestion {
                            text: ko_text,
                            mode: Mode::Korean,
                            reason: SuggestionReason::AutoLangSwitch,
                            score: diff,
                            breakdown: ScoreBreakdown {
                                lm_score: ko_lp - en_lp,
                                context_score: ctx_b,
                                personal_score: p_bias,
                                detail: "on_key(EN->KO)".to_string(),
                                ..Default::default()
                            },
                        });
                    }
                }
            }
        }
        None
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        let keys = Self::keys_to_string(ctx.keys)?;
        let n = keys.len();
        let (ko_default, ko_viol) = keys_to_hangul(&keys);
        let ctx_b = self.context_bias(ctx.prev_words, ctx.app_profile);
        let p_bias = self.personal.word_bias(&keys);

        let pure_en = self
            .en_segment_score(&keys, true, true)
            .map(|s| s - ctx_b - p_bias);

        let (pure_ko, pure_ko_text, pure_ko_is_slang) =
            if let Some((s, txt, slang)) = self.ko_segment_score(&keys, true, true) {
                (Some(s + ctx_b + p_bias), txt, slang)
            } else {
                (None, ko_default.clone(), false)
            };

        // Segmental Viterbi DP (토큰 내 섞어쓰기)
        let mut best_mix: Option<(f32, Vec<(u8, String)>)> = None;
        if n >= 4 && !ctx.manual_switch {
            let neg = f32::NEG_INFINITY;
            let mut dp: Vec<[(f32, Option<Vec<(u8, String)>>); 3]> =
                vec![[(neg, None), (neg, None), (neg, None)]; n + 1];
            dp[0][2] = (0.0, Some(Vec::new()));

            for i in 0..n {
                for last in 0..3 {
                    let (base, segs_opt) = (dp[i][last].0, dp[i][last].1.clone());
                    let Some(segs) = segs_opt else {
                        continue;
                    };
                    if base == neg {
                        continue;
                    }
                    for j in (i + 1)..=n {
                        if i == 0 && j == n {
                            continue;
                        }
                        let piece = &keys[i..j];
                        let (is_s, is_e) = (i == 0, j == n);
                        if last != 1 {
                            if let Some(s_en) = self.en_segment_score(piece, is_s, is_e) {
                                let add = s_en
                                    + self.seg_penalty
                                    + if last != 2 { self.switch_penalty } else { 0.0 };
                                let cand = base + add;
                                if cand > dp[j][1].0 {
                                    let mut next = segs.clone();
                                    next.push((1, piece.to_string()));
                                    dp[j][1] = (cand, Some(next));
                                }
                            }
                        }
                        if last != 0 {
                            if let Some((s_ko, ktxt, _)) = self.ko_segment_score(piece, is_s, is_e) {
                                let add = s_ko
                                    + self.seg_penalty
                                    + if last != 2 { self.switch_penalty } else { 0.0 };
                                let cand = base + add;
                                if cand > dp[j][0].0 {
                                    let mut next = segs.clone();
                                    next.push((0, ktxt));
                                    dp[j][0] = (cand, Some(next));
                                }
                            }
                        }
                    }
                }
            }

            let top = if dp[n][0].0 >= dp[n][1].0 {
                &dp[n][0]
            } else {
                &dp[n][1]
            };
            if let Some(ref segs) = top.1 {
                if segs.len() >= 2 {
                    best_mix = Some((top.0, segs.clone()));
                }
            }
        }

        let ko_raw_lp = self.key_logp(&keys, true, true, true) + ctx_b + p_bias;
        let mut pure_best = f32::NEG_INFINITY;
        if let Some(s) = pure_en {
            pure_best = pure_best.max(s);
        }
        if let Some(s) = pure_ko {
            pure_best = pure_best.max(s);
        }
        if !ko_viol.is_empty() {
            pure_best = pure_best.max(ko_raw_lp);
        }

        if let Some((mix_score, mix_segs)) = best_mix {
            let mix_margin = mix_score - pure_best;
            if mix_margin > self.mix_margin {
                let out_text: String = mix_segs.iter().map(|(_, t)| t.as_str()).collect();
                let out_mode = if mix_segs.last().unwrap().0 == 1 {
                    Mode::English
                } else {
                    Mode::Korean
                };
                return Some(Suggestion {
                    text: out_text,
                    mode: out_mode,
                    reason: SuggestionReason::MixedLang,
                    score: mix_margin,
                    breakdown: ScoreBreakdown {
                        lm_score: mix_score,
                        context_score: ctx_b,
                        personal_score: p_bias,
                        detail: "MixedLang".to_string(),
                        ..Default::default()
                    },
                });
            }
        }

        let req_switch = if ctx.manual_switch {
            15.0
        } else {
            self.pure_switch_margin
        };

        match ctx.mode {
            Mode::Korean => {
                if pure_ko_is_slang {
                    if pure_ko_text != ko_default {
                        return Some(Suggestion {
                            text: pure_ko_text,
                            mode: Mode::Korean,
                            reason: SuggestionReason::Choseong,
                            score: 4.0,
                            breakdown: ScoreBreakdown {
                                detail: "Choseong".to_string(),
                                ..Default::default()
                            },
                        });
                    }
                    return None;
                }

                if let Some(s_en) = pure_en {
                    if n >= 2 {
                        if !ko_viol.is_empty() {
                            if let Some(typo) = self.try_typo_correction(&keys, &ko_default, &ko_viol) {
                                let en_lp = self.en_word_logp.get(&keys.to_ascii_lowercase()).copied();
                                if en_lp.map_or(true, |v| v < -11.5) {
                                    return Some(typo);
                                }
                            }
                            let diff = s_en - ko_raw_lp;
                            if diff > req_switch {
                                return Some(Suggestion {
                                    text: keys,
                                    mode: Mode::English,
                                    reason: SuggestionReason::AutoLangSwitch,
                                    score: diff,
                                    breakdown: ScoreBreakdown {
                                        lm_score: s_en - ko_raw_lp,
                                        context_score: -ctx_b,
                                        personal_score: -p_bias,
                                        detail: "KO->EN(broken_ko)".to_string(),
                                        ..Default::default()
                                    },
                                });
                            }
                            return None;
                        } else {
                            let eff_req = if n <= 3 { req_switch.max(4.5) } else { req_switch };
                            let diff = s_en - pure_ko.unwrap_or(f32::NEG_INFINITY);
                            if diff > eff_req {
                                return Some(Suggestion {
                                    text: keys,
                                    mode: Mode::English,
                                    reason: SuggestionReason::AutoLangSwitch,
                                    score: diff,
                                    breakdown: ScoreBreakdown {
                                        lm_score: diff,
                                        context_score: -ctx_b,
                                        personal_score: -p_bias,
                                        detail: "KO->EN".to_string(),
                                        ..Default::default()
                                    },
                                });
                            }
                        }
                    }
                }
                self.try_typo_correction(&keys, &ko_default, &ko_viol)
            }
            Mode::English => {
                if let (Some(s_ko), Some(s_en)) = (pure_ko, pure_en) {
                    let diff = s_ko - s_en;
                    let mut eff_req = req_switch;
                    if n <= 2 && !pure_ko_is_slang {
                        if let Some(&en_lp) = self.en_word_logp.get(&keys.to_ascii_lowercase()) {
                            if en_lp > -10.0 {
                                eff_req = eff_req.max(5.5);
                            }
                        }
                    }
                    if diff > eff_req {
                        return Some(Suggestion {
                            text: pure_ko_text,
                            mode: Mode::Korean,
                            reason: if pure_ko_is_slang {
                                SuggestionReason::Choseong
                            } else {
                                SuggestionReason::AutoLangSwitch
                            },
                            score: diff,
                            breakdown: ScoreBreakdown {
                                lm_score: diff,
                                context_score: ctx_b,
                                personal_score: p_bias,
                                detail: "EN->KO".to_string(),
                                ..Default::default()
                            },
                        });
                    }
                }
                None
            }
        }
    }

    fn feedback(&mut self, signal: Feedback) {
        self.personal.observe(signal);
    }
}
