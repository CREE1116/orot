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

use crate::types::{Feedback, Mode};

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
            Feedback::Accepted { keys, mode } => (keys, mode, 1.0f32, false),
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

    pub fn clear(&mut self) {
        self.exact.clear();
        self.trigrams.clear();
        self.recent.clear();
        self.updates = 0;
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
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tsv.tmp");
        let mut f = fs::File::create(&tmp)?;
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
        f.flush()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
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
                _ => {}
            }
        }
        Ok(self.exact.len())
    }
}
