//! 온라인 개인화 학습 v2 (`docs/MODEL.md` 교훈 반영).
//!
//! 핵심 원칙:
//! - 절대 기본 모델을 무조건 덮어쓰지 않고 **가산 로그-오즈 증거**로만 작용한다.
//! - **2키 미만 학습 금지** (`o -> ㅐ`, `dh` 오학습 사고 원천 방지).
//! - 기본 모델 사전 확률(스무딩)을 유지하며, 시간 감쇠(decay)로 오래된 오학습을 자연 소멸시킨다.

use std::collections::HashMap;

use crate::types::{Feedback, Mode};

#[derive(Debug, Clone, Default)]
struct WordEvidence {
    ko: f32,
    en: f32,
}

#[derive(Debug, Clone)]
pub struct PersonalModel {
    words: HashMap<String, WordEvidence>,
    /// 증거를 로그-오즈로 변환할 때의 사전 강도 (MODEL.md의 β=30 정신 계승)
    prior_strength: f32,
    /// 최대 가산 로그-오즈 상한 (기본 모델을 무제한으로 덮어쓰지 못하게 제한)
    max_bias: f32,
    /// 감쇠 계수 (매 업데이트 주기마다 완만하게 감쇠)
    decay: f32,
    updates: u64,
}

impl Default for PersonalModel {
    fn default() -> Self {
        Self {
            words: HashMap::new(),
            prior_strength: 12.0,
            max_bias: 4.0,
            decay: 0.995,
            updates: 0,
        }
    }
}

impl PersonalModel {
    /// 특정 키열에 대한 개인화 로그-오즈 바이어스 (>0 KO 쪽, <0 EN 쪽).
    pub fn word_bias(&self, keys: &str) -> f32 {
        if keys.len() < 2 {
            return 0.0;
        }
        let low = keys.to_ascii_lowercase();
        let Some(ev) = self.words.get(&low) else {
            return 0.0;
        };
        let p_ko = (ev.ko + self.prior_strength) / (ev.ko + ev.en + 2.0 * self.prior_strength);
        let log_odds = (p_ko / (1.0 - p_ko)).ln();
        (log_odds * 2.5).clamp(-self.max_bias, self.max_bias)
    }

    pub fn observe(&mut self, signal: Feedback) {
        let (keys, mode, weight) = match signal {
            Feedback::Accepted { keys, mode } => (keys, mode, 1.0f32),
            Feedback::Reverted { keys, intended_mode } => (keys, intended_mode, 6.0f32),
            Feedback::ManualSwitch { keys, target_mode } => (keys, target_mode, 6.0f32),
        };
        // 2키 미만은 절대 학습하지 않음 (o -> ㅐ 사고 방지)
        if keys.len() < 2 || !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return;
        }
        let low = keys.to_ascii_lowercase();
        let entry = self.words.entry(low).or_default();
        match mode {
            Mode::Korean => entry.ko += weight,
            Mode::English => entry.en += weight,
        }
        self.updates += 1;
        if self.updates % 64 == 0 {
            self.apply_decay();
        }
    }

    fn apply_decay(&mut self) {
        self.words.retain(|_, ev| {
            ev.ko *= self.decay;
            ev.en *= self.decay;
            ev.ko + ev.en >= 0.2
        });
    }
}
