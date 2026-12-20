pub mod decoder;
pub mod hangul;
pub mod personal;
pub mod types;

pub use decoder::OrotAdvisor;
pub use types::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, PrevWord, ScoreBreakdown,
    Suggestion, SuggestionReason,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn model_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("models")
            .join("orot_v1.dat")
    }

    fn to_ks(s: &str) -> Vec<KeyStroke> {
        s.chars()
            .map(|c| KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
            .collect()
    }

    #[test]
    fn mixed_and_guard_cases() {
        let mut adv = OrotAdvisor::load_from_path(model_path()).expect("load model");
        for (keys, expected) in [
            ("gitdpekrk", "git에다가"),
            ("shiftrk", "shift가"),
            ("APIfmf", "API를"),
            ("commitgoTek", "commit했다"),
            ("dlrjgit", "이거git"),
        ] {
            let ks = to_ks(keys);
            let ctx = AdvisorContext {
                keys: &ks,
                mode: Mode::English,
                manual_switch: false,
                prev_words: &[],
                app_profile: AppProfile::Normal,
            };
            let sug = adv.on_word_end(&ctx).expect(keys);
            assert_eq!(sug.text, expected, "failed on {keys}");
        }

        // 가드: 잘리면 안 되는 순수 영단어
        for guard in ["github", "modeling", "serverless", "gitignore", "hello"] {
            let ks = to_ks(guard);
            let ctx = AdvisorContext {
                keys: &ks,
                mode: Mode::English,
                manual_switch: false,
                prev_words: &[],
                app_profile: AppProfile::Normal,
            };
            assert!(adv.on_word_end(&ctx).is_none(), "guard {guard} should stay untouched");
        }
    }

    #[test]
    fn typo_correction_tier1_and_tier2() {
        let mut adv = OrotAdvisor::load_from_path(model_path()).expect("load model");

        // Tier 1: 조합 깨짐 (사람ㄷ르 -> 사람들)
        let ks = to_ks("tkfkaefm");
        let ctx = AdvisorContext {
            keys: &ks,
            mode: Mode::Korean,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        let sug = adv.on_word_end(&ctx).expect("should fix 사람ㄷ르");
        assert_eq!(sug.text, "사람들");
        assert_eq!(sug.reason, SuggestionReason::TypoCorrection);

        // Tier 2: Shift 누락 (게속 -> 계속)
        let ks2 = to_ks("rpthr");
        let ctx2 = AdvisorContext {
            keys: &ks2,
            mode: Mode::Korean,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        let sug2 = adv.on_word_end(&ctx2).expect("should fix 게속");
        assert_eq!(sug2.text, "계속");
        assert_eq!(sug2.reason, SuggestionReason::TypoCorrection);
    }

    #[test]
    fn personal_learning_guards_single_key() {
        let mut adv = OrotAdvisor::load_from_path(model_path()).expect("load model");
        // 1키('o')는 반복 피드백해도 학습되지 않아야 함 (o -> ㅐ 사고 방지)
        for _ in 0..20 {
            adv.feedback(Feedback::Reverted {
                keys: "o".to_string(),
                intended_mode: Mode::Korean,
            });
        }
        let ks = to_ks("o");
        let ctx = AdvisorContext {
            keys: &ks,
            mode: Mode::English,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        assert!(adv.on_word_end(&ctx).is_none(), "single key 'o' must not flip to ㅐ");
    }
}
