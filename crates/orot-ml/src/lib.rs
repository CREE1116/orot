pub mod channel;
pub mod context_lm;
pub mod decoder;
pub mod hangul;
pub mod ja_pack;
pub mod key_channel;
pub mod lang_pack;
pub mod mmap_store;
pub mod opack;
pub mod personal;
pub mod pinyin;
pub mod romaji;
pub mod syllable;
pub mod types;
pub mod v6;
pub mod zh_pack;

pub use context_lm::ContextLm;
pub use decoder::OrotAdvisor;
pub use ja_pack::JaPack;
pub use lang_pack::{ComposerKind, LangPack};
pub use opack::{MmapLangPack, OpackFile, PackDescriptor};
pub use zh_pack::ZhPack;
pub use types::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, PrevWord, ScoreBreakdown,
    Suggestion, SuggestionReason,
};
pub use v6::{DecodeMode, MbrConfig, SegKind, V6Decoder};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn model_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("models")
            .join("orot_v2.dat")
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
            ("PRdmf", "PR을"),
            ("ipfmf", "ip를"),
            ("gitdmhf", "git으로"), // 오타 낀 혼합어 (조사 도치 + 영어+조사)
            ("gitdmfh", "git으로"), // 정타 혼합어
            ("commitgoTek", "commit했다"),
            ("commitgotek", "commit했다"), // 오타 낀 혼합어 (Shift 누락 + 영어+어미)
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

        // Tier 2: Shift 누락 (있엇어 -> 있었어)
        let ks2 = to_ks("dlTdjtdj");
        let ctx2 = AdvisorContext {
            keys: &ks2,
            mode: Mode::Korean,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        let sug2 = adv.on_word_end(&ctx2).expect("should fix 있엇어");
        assert_eq!(sug2.text, "있었어");
        assert_eq!(sug2.reason, SuggestionReason::TypoCorrection);

        // Tier 2: 긴 OOV 한글 도치 (생가갷봐 -> 생각해봐)
        let ks_long = to_ks("todrkrogqhk");
        let ctx_long = AdvisorContext {
            keys: &ks_long,
            mode: Mode::Korean,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        let sug_long = adv.on_word_end(&ctx_long).expect("should fix 생가갷봐");
        assert_eq!(sug_long.text, "생각해봐");

        // 가드: 정상 외래어 변형(스탭)은 오교정하지 않음
        let ks_staff = to_ks("tmxoq");
        let ctx_staff = AdvisorContext {
            keys: &ks_staff,
            mode: Mode::Korean,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        assert!(
            adv.on_word_end(&ctx_staff).is_none(),
            "스탭 should not be over-corrected to 스텝"
        );

        // 2키 한글 전환 문맥 테스트 (오롯이 우리 word fh -> 로)
        let prev = vec![
            PrevWord { text: "오롯이".to_string(), mode: Mode::Korean },
            PrevWord { text: "우리".to_string(), mode: Mode::Korean },
            PrevWord { text: "word".to_string(), mode: Mode::English },
        ];
        let ks3 = to_ks("fh");
        let ctx3 = AdvisorContext {
            keys: &ks3,
            mode: Mode::English,
            manual_switch: false,
            prev_words: &prev,
            app_profile: AppProfile::Normal,
        };
        let sug3 = adv.on_word_end(&ctx3).expect("should switch fh -> 로");
        assert_eq!(sug3.text, "로");
    }

    /// v5 알려진 회귀: 소문자 `pr` + 조사가 영어+조사 대신 한글(`덱을`)로 교정된다.
    /// 디코더에서 고치면 `#[ignore]`를 떼고 `mixed_and_guard_cases`로 옮긴다.
    #[test]
    #[ignore = "v5 regression: prdmf -> 덱을"]
    fn known_regression_lowercase_pr_josa() {
        let mut adv = OrotAdvisor::load_from_path(model_path()).expect("load model");
        let ks = to_ks("prdmf");
        let ctx = AdvisorContext {
            keys: &ks,
            mode: Mode::English,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        assert_eq!(adv.on_word_end(&ctx).map(|s| s.text).as_deref(), Some("pr을"));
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

        // L2-SP 온디바이스 습관 학습: 되돌리기 피드백 시 개인화 델타가 안전 범위 내에서 반영됨
        let ks_sw = to_ks("flsnrtm");
        let ctx_sw = AdvisorContext {
            keys: &ks_sw,
            mode: Mode::English,
            manual_switch: false,
            prev_words: &[],
            app_profile: AppProfile::Normal,
        };
        let _ = adv.on_word_end(&ctx_sw);
        adv.feedback(Feedback::Reverted {
            keys: "flsnrtm".to_string(),
            intended_mode: Mode::English,
        });
        assert!(adv.personal_entry_count() >= 1);
    }
}
