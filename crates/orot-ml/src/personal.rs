//! 계층적 온라인 개인화 학습 v2 (Hierarchical Personalization).
//!
//! 3계층 백오프 보간:
//!   1. Exact 키열 카운트 (가장 구체적, 2키 미만 학습 금지)
//!   2. 키 3-gram 카운트 (개발자 고유 어휘·접두사·오타 패턴 일반화)
//!   3. 최근 단어 캐시 (세션 내 방금 쓴 용어/식별자 부스트)
//!
//! 되돌리기(Reverted) / 수동 전환(ManualSwitch)은 강한 음성·양성 업데이트로 즉시 반영하며,
//! 모든 계층은 기본 모델을 덮어쓰지 않고 상한이 있는 가산 로그-오즈로만 작용한다.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::decoder::NUM_FEATURES;
use crate::types::{Feedback, Mode};

/// 배운 말 파일을 통째로 바꾼다. 사용자가 쓴 말이 담기므로 본인만 읽게 만든다.
pub fn write_file(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tsv.tmp");
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(&tmp)?.write_all(content)?;
    fs::rename(&tmp, path)
}

#[derive(Debug, Clone)]
pub struct OnlineExample {
    pub cands: Vec<[f32; NUM_FEATURES]>,
    pub gold_idx: usize,
    pub weight: f32,
}

#[derive(Debug, Clone, Default)]
struct Evidence {
    ko: f32,
    en: f32,
}

#[derive(Debug, Clone)]
pub struct PersonalModel {
    exact: HashMap<String, Evidence>,
    trigrams: HashMap<String, Evidence>,
    recent: VecDeque<(String, Mode)>,
    exact_prior: f32,
    tri_prior: f32,
    max_bias: f32,
    decay: f32,
    recent_cap: usize,
    updates: u64,
    /// L2-SP 온디바이스 주기적 습관 학습용 개인 가중치 델타 (w = w_0 + delta_w).
    delta_w: [f32; NUM_FEATURES],
    online_buf: VecDeque<OnlineExample>,
    online_pending: usize,
}

impl Default for PersonalModel {
    fn default() -> Self {
        Self {
            exact: HashMap::new(),
            trigrams: HashMap::new(),
            recent: VecDeque::with_capacity(128),
            exact_prior: 12.0,
            tri_prior: 24.0,
            max_bias: 4.5,
            decay: 0.995,
            recent_cap: 128,
            updates: 0,
            delta_w: [0.0; NUM_FEATURES],
            online_buf: VecDeque::with_capacity(64),
            online_pending: 0,
        }
    }
}

impl PersonalModel {
    fn log_odds(ev: &Evidence, prior: f32) -> f32 {
        let p_ko = (ev.ko + prior) / (ev.ko + ev.en + 2.0 * prior);
        (p_ko / (1.0 - p_ko)).ln()
    }

    /// 계층적 백오프 보간 로그-오즈 (>0 KO 쪽, <0 EN 쪽).
    pub fn word_bias(&self, keys: &str) -> f32 {
        if keys.len() < 2 {
            return 0.0;
        }
        let low = keys.to_ascii_lowercase();

        // 1) Exact 계층
        let (exact_val, exact_mass) = if let Some(ev) = self.exact.get(&low) {
            (Self::log_odds(ev, self.exact_prior) * 2.5, ev.ko + ev.en)
        } else {
            (0.0, 0.0)
        };

        // 2) 키 3-gram 백오프 계층 (Exact가 비어있거나 약할수록 비중 증가)
        let tri_val = if low.len() >= 3 {
            let b = low.as_bytes();
            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for i in 0..=(b.len() - 3) {
                let g = std::str::from_utf8(&b[i..i + 3]).unwrap_or("");
                if let Some(ev) = self.trigrams.get(g) {
                    sum += Self::log_odds(ev, self.tri_prior);
                    cnt += 1;
                }
            }
            if cnt > 0 {
                (sum / cnt as f32) * 1.6
            } else {
                0.0
            }
        } else {
            0.0
        };

        // 3) 최근 단어 캐시 (최근 사용 단어 약한 부스트)
        let mut recent_val = 0.0f32;
        let mut rec_w = 0.8f32;
        for (rk, rm) in self.recent.iter().rev() {
            if rk == &low {
                recent_val += match rm {
                    Mode::Korean => rec_w,
                    Mode::English => -rec_w,
                };
                break;
            }
            rec_w *= 0.96;
            if rec_w < 0.1 {
                break;
            }
        }

        // Exact 증거량에 따른 부드러운 보간 (λ = exact_mass / (exact_mass + 8.0))
        let lam = exact_mass / (exact_mass + 8.0);
        let combined = lam * exact_val + (1.0 - lam) * tri_val + recent_val;
        combined.clamp(-self.max_bias, self.max_bias)
    }

    pub fn observe(&mut self, signal: Feedback) {
        let (keys, mode, weight, is_strong) = match signal {
            Feedback::Accepted { keys, mode, .. } => (keys, mode, 1.0f32, false),
            Feedback::Reverted { keys, intended_mode } => (keys, intended_mode, 8.0f32, true),
            Feedback::ManualSwitch { keys, target_mode } => (keys, target_mode, 6.0f32, true),
        };
        // 2키 미만은 절대 학습하지 않음 (o -> ㅐ 사고 방지)
        if keys.len() < 2 || !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return;
        }
        let low = keys.to_ascii_lowercase();

        // 1) Exact 계층 업데이트
        let entry = self.exact.entry(low.clone()).or_default();
        match mode {
            Mode::Korean => entry.ko += weight,
            Mode::English => entry.en += weight,
        }

        // 2) 키 3-gram 계층 업데이트
        if low.len() >= 3 {
            let tri_w = if is_strong { weight * 0.5 } else { weight * 0.25 };
            let b = low.as_bytes();
            for i in 0..=(b.len() - 3) {
                let g = std::str::from_utf8(&b[i..i + 3]).unwrap().to_string();
                let te = self.trigrams.entry(g).or_default();
                match mode {
                    Mode::Korean => te.ko += tri_w,
                    Mode::English => te.en += tri_w,
                }
            }
        }

        // 3) 최근 단어 캐시 업데이트 (Undo 시 이전 엔트리 제거 후 의도 모드로 갱신)
        if is_strong {
            self.recent.retain(|(rk, _)| rk != &low);
        }
        if self.recent.len() >= self.recent_cap {
            self.recent.pop_front();
        }
        self.recent.push_back((low, mode));

        self.updates += 1;
        if self.updates % 64 == 0 {
            self.apply_decay();
        }
    }

    fn apply_decay(&mut self) {
        let d = self.decay;
        self.exact.retain(|_, ev| {
            ev.ko *= d;
            ev.en *= d;
            ev.ko + ev.en >= 0.2
        });
        self.trigrams.retain(|_, ev| {
            ev.ko *= d;
            ev.en *= d;
            ev.ko + ev.en >= 0.2
        });
    }

    pub fn entry_count(&self) -> usize {
        self.exact.len()
    }

    pub fn delta_weights(&self) -> &[f32; NUM_FEATURES] {
        &self.delta_w
    }

    /// 유저 피드백 예제를 버퍼에 적재하고, 주기(16건) 또는 강한 되돌림 시
    /// L2-SP 정규화 Softmax CRF 경사하강으로 `delta_w`를 갱신한다.
    pub fn record_online_example(
        &mut self,
        base_w: &[f32; NUM_FEATURES],
        ex: OnlineExample,
        immediate: bool,
    ) {
        if ex.cands.len() < 2 || ex.gold_idx >= ex.cands.len() {
            return;
        }
        if self.online_buf.len() >= 64 {
            self.online_buf.pop_front();
        }
        self.online_buf.push_back(ex);
        self.online_pending += 1;

        if immediate || self.online_pending >= 16 {
            self.fit_online_l2sp(base_w);
            self.online_pending = 0;
        }
    }

    /// L2-SP (Anchor-Regularized) Softmax CRF 온디바이스 미세학습:
    /// L(Δw) = -Σ c_i log P_{w0 + Δw}(y_i* | x_i) + (λ/2) ||Δw||^2
    fn fit_online_l2sp(&mut self, base_w: &[f32; NUM_FEATURES]) {
        if self.online_buf.is_empty() {
            return;
        }
        let lambda = 0.5f32;
        let lr = 0.04f32;
        let steps = 5usize;
        let inv_n = 1.0f32 / (self.online_buf.len() as f32);

        for _ in 0..steps {
            let mut grad = [0.0f32; NUM_FEATURES];
            for ex in &self.online_buf {
                let mut scores = Vec::with_capacity(ex.cands.len());
                let mut max_s = f32::NEG_INFINITY;
                for feats in &ex.cands {
                    let mut s = 0.0f32;
                    for j in 0..NUM_FEATURES {
                        s += (base_w[j] + self.delta_w[j]) * feats[j];
                    }
                    if s > max_s {
                        max_s = s;
                    }
                    scores.push(s);
                }
                let mut z = 0.0f32;
                for s in &mut scores {
                    *s = (*s - max_s).exp();
                    z += *s;
                }
                let gf = &ex.cands[ex.gold_idx];
                for j in 0..NUM_FEATURES {
                    let mut exp_f = 0.0f32;
                    for (ci, feats) in ex.cands.iter().enumerate() {
                        exp_f += (scores[ci] / z) * feats[j];
                    }
                    grad[j] += ex.weight * (exp_f - gf[j]) * inv_n;
                }
            }
            for j in 0..NUM_FEATURES {
                let g = grad[j] + lambda * self.delta_w[j];
                self.delta_w[j] = (self.delta_w[j] - lr * g).clamp(-1.5, 1.5);
            }
        }
    }

    pub fn clear(&mut self) {
        self.exact.clear();
        self.trigrams.clear();
        self.recent.clear();
        self.updates = 0;
        self.delta_w = [0.0; NUM_FEATURES];
        self.online_buf.clear();
        self.online_pending = 0;
    }

    pub fn remove_exact(&mut self, key: &str) -> bool {
        let low = key.to_ascii_lowercase();
        let removed = self.exact.remove(&low).is_some();
        if removed {
            self.recent.retain(|(rk, _)| rk != &low);
        }
        removed
    }

    /// 학습된 단어 목록을 TSV(`key\tko\ten`)로 반환 (총 증거량 내림차순).
    pub fn dump_exact_tsv(&self) -> String {
        let mut items: Vec<(&String, &Evidence)> = self.exact.iter().collect();
        items.sort_by(|a, b| {
            let ta = a.1.ko + a.1.en;
            let tb = b.1.ko + b.1.en;
            tb.partial_cmp(&ta)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(b.0))
        });
        let mut out = String::new();
        for (k, ev) in items {
            out.push_str(&format!("{}\t{:.2}\t{:.2}\n", k, ev.ko, ev.en));
        }
        out
    }

    pub fn save_to_path<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        write_file(path.as_ref(), &self.file()?)
    }

    pub fn file(&self) -> io::Result<Vec<u8>> {
        let mut f = Vec::new();
        writeln!(f, "META\t{}", self.updates)?;
        let mut exact_items: Vec<(&String, &Evidence)> = self.exact.iter().collect();
        exact_items.sort_by(|a, b| a.0.cmp(b.0));
        for (k, ev) in exact_items {
            writeln!(f, "EXACT\t{}\t{:.4}\t{:.4}", k, ev.ko, ev.en)?;
        }
        let mut tri_items: Vec<(&String, &Evidence)> = self.trigrams.iter().collect();
        tri_items.sort_by(|a, b| a.0.cmp(b.0));
        for (g, ev) in tri_items {
            writeln!(f, "TRI\t{}\t{:.4}\t{:.4}", g, ev.ko, ev.en)?;
        }
        for (idx, &dw) in self.delta_w.iter().enumerate() {
            if dw.abs() >= 1e-4 {
                writeln!(f, "W_DELTA\t{}\t{:.5}", idx, dw)?;
            }
        }
        Ok(f)
    }

    pub fn load_from_path<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        let content = fs::read_to_string(path)?;
        self.clear();
        for line in content.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            match parts.as_slice() {
                ["META", u] => {
                    if let Ok(val) = u.parse::<u64>() {
                        self.updates = val;
                    }
                }
                ["EXACT", k, ko, en] => {
                    if k.len() >= 2 && k.bytes().all(|b| b.is_ascii_alphabetic()) {
                        if let (Ok(ko_v), Ok(en_v)) = (ko.parse::<f32>(), en.parse::<f32>()) {
                            if ko_v.is_finite() && en_v.is_finite() && (ko_v > 0.0 || en_v > 0.0) {
                                self.exact.insert(
                                    k.to_ascii_lowercase(),
                                    Evidence { ko: ko_v, en: en_v },
                                );
                            }
                        }
                    }
                }
                ["TRI", g, ko, en] => {
                    if g.len() == 3 && g.bytes().all(|b| b.is_ascii_alphabetic()) {
                        if let (Ok(ko_v), Ok(en_v)) = (ko.parse::<f32>(), en.parse::<f32>()) {
                            if ko_v.is_finite() && en_v.is_finite() && (ko_v > 0.0 || en_v > 0.0) {
                                self.trigrams.insert(
                                    g.to_ascii_lowercase(),
                                    Evidence { ko: ko_v, en: en_v },
                                );
                            }
                        }
                    }
                }
                ["W_DELTA", idx_s, val_s] => {
                    if let (Ok(idx), Ok(val)) = (idx_s.parse::<usize>(), val_s.parse::<f32>()) {
                        if idx < NUM_FEATURES && val.is_finite() {
                            self.delta_w[idx] = val.clamp(-1.5, 1.5);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(self.exact.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feat(idx: usize) -> [f32; NUM_FEATURES] {
        let mut f = [0.0; NUM_FEATURES];
        f[idx] = 1.0;
        f
    }

    fn ex(gold_idx: usize) -> OnlineExample {
        OnlineExample { cands: vec![feat(0), feat(1)], gold_idx, weight: 1.0 }
    }

    #[test]
    fn online_fit_moves_toward_gold_and_stays_clamped() {
        let base = [0.0; NUM_FEATURES];
        let mut pm = PersonalModel::default();
        pm.record_online_example(&base, ex(1), true);
        let dw = *pm.delta_weights();
        assert!(dw[1] > 0.0 && dw[0] < 0.0, "gold feature must gain weight: {dw:?}");
        assert!(dw[2..].iter().all(|&v| v == 0.0), "unused features must stay 0");

        for _ in 0..200 {
            pm.record_online_example(&base, ex(1), true);
        }
        assert!(pm.delta_weights().iter().all(|v| v.abs() <= 1.5));
    }

    #[test]
    fn online_fit_waits_for_batch_unless_immediate() {
        let base = [0.0; NUM_FEATURES];
        let mut pm = PersonalModel::default();
        for _ in 0..15 {
            pm.record_online_example(&base, ex(1), false);
        }
        assert!(pm.delta_weights().iter().all(|&v| v == 0.0), "no fit before 16 examples");
        pm.record_online_example(&base, ex(1), false);
        assert!(pm.delta_weights()[1] > 0.0, "16th example triggers fit");
    }

    #[test]
    fn online_fit_ignores_invalid_examples() {
        let base = [0.0; NUM_FEATURES];
        let mut pm = PersonalModel::default();
        pm.record_online_example(&base, ex(2), true); // gold out of range
        pm.record_online_example(
            &base,
            OnlineExample { cands: vec![feat(0)], gold_idx: 0, weight: 1.0 }, // single cand
            true,
        );
        assert!(pm.delta_weights().iter().all(|&v| v == 0.0));
    }

    #[test]
    fn delta_weights_roundtrip_and_clear() {
        let base = [0.0; NUM_FEATURES];
        let mut pm = PersonalModel::default();
        pm.record_online_example(&base, ex(1), true);
        let saved = *pm.delta_weights();

        let path = std::env::temp_dir()
            .join(format!("orot_personal_test_{}.tsv", std::process::id()));
        pm.save_to_path(&path).expect("save");
        let mut loaded = PersonalModel::default();
        loaded.load_from_path(&path).expect("load");
        let _ = fs::remove_file(&path);
        for (a, b) in saved.iter().zip(loaded.delta_weights()) {
            assert!((a - b).abs() < 1e-4, "{saved:?} vs {:?}", loaded.delta_weights());
        }

        loaded.clear();
        assert!(loaded.delta_weights().iter().all(|&v| v == 0.0));
    }

    #[test]
    fn load_rejects_bad_delta_lines() {
        let path = std::env::temp_dir()
            .join(format!("orot_personal_bad_{}.tsv", std::process::id()));
        fs::write(
            &path,
            format!("W_DELTA\t{NUM_FEATURES}\t1.0\nW_DELTA\t0\tNaN\nW_DELTA\t1\t99\n"),
        )
        .unwrap();
        let mut pm = PersonalModel::default();
        pm.load_from_path(&path).expect("load");
        let _ = fs::remove_file(&path);
        let dw = pm.delta_weights();
        assert_eq!(dw[0], 0.0, "NaN must be ignored");
        assert_eq!(dw[1], 1.5, "out-of-range value must be clamped");
    }
}
