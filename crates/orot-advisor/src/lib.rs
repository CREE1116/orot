//! `orot-core`와 `orot-ml`을 잇는 유일한 어댑터. macOS·Linux(FFI), Windows 데몬, WASM이 모두 이것을 쓴다.
//!
//! 모델은 조언자일 뿐이다. 모델이 없거나 패닉해도 두벌식 입력과 한영전환은 `orot-core`만으로 계속된다.

pub mod candidates;
pub use candidates::{candidates, Candidate};
pub use orot_ml::personal::write_file as write_personal;

use orot_core::{
    Advisor as CoreAdvisor, AdvisorContext as CoreContext, AppProfile, Feedback as CoreFeedback,
    KeyStroke, Layout, Mode, Suggestion as CoreSuggestion, SuggestionReason as CoreReason,
};
pub use orot_ml::{ContextLm, DecodeMode, MbrConfig};
use orot_ml::{
    Advisor as MlAdvisor, AdvisorContext as MlContext, AppProfile as MlAppProfile,
    Feedback as MlFeedback, KeyStroke as MlKeyStroke, Mode as MlMode, OrotAdvisor,
    PrevWord as MlPrevWord, Suggestion as MlSuggestion, SuggestionReason as MlReason, V6Decoder,
};
use std::io::{self, Cursor, Read};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

const OROT3_MAGIC: &[u8] = b"OROT3BIN";

pub enum Model {
    V5(OrotAdvisor),
    V6(V6Decoder),
}

/// 두 디코더가 같은 이름의 메서드를 가지므로 그대로 위임한다.
macro_rules! each {
    ($self:expr, $m:ident => $e:expr) => {
        match $self {
            Model::V5($m) => $e,
            Model::V6($m) => $e,
        }
    };
}

fn is_v6(head: &[u8]) -> bool {
    head.starts_with(OROT3_MAGIC)
        || String::from_utf8_lossy(head)
            .lines()
            .take(12)
            .any(|l| l.trim() == "format\torot/2")
}

/// 깨진 모델 파일은 파서 안에서 패닉할 수도 있으므로 로드 오류로 바꾼다.
fn guard_load<T>(f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(io::Error::new(io::ErrorKind::InvalidData, "model loader panicked")))
}

impl Model {
    pub fn load_from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        if path.is_dir() {
            return guard_load(|| Ok(Self::V6(V6Decoder::from_pack_dir(path)?)));
        }
        let mut head = Vec::new();
        std::fs::File::open(path)?.take(512).read_to_end(&mut head)?;
        guard_load(|| {
            Ok(if is_v6(&head) {
                Self::V6(V6Decoder::load_from_path(path)?)
            } else {
                Self::V5(OrotAdvisor::load_from_path(path)?)
            })
        })
    }

    pub fn load_from_bytes(bytes: &[u8]) -> io::Result<Self> {
        let head = &bytes[..bytes.len().min(512)];
        guard_load(|| {
            if head.starts_with(b"OPACK2\0\0") && bytes.len() >= 12 {
                let count = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
                let mut cur = 12usize;
                let mut files = Vec::with_capacity(count);
                for _ in 0..count {
                    if cur + 4 > bytes.len() {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "opack2 len eof"));
                    }
                    let len = u32::from_le_bytes(bytes[cur..cur + 4].try_into().unwrap()) as usize;
                    cur += 4;
                    if cur + len > bytes.len() {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "opack2 body eof"));
                    }
                    files.push(orot_ml::opack::OpackFile::from_bytes(bytes[cur..cur + len].to_vec())?);
                    cur += len;
                }
                return Ok(Self::V6(V6Decoder::from_opack_files(&files)?));
            }
            Ok(if head.starts_with(OROT3_MAGIC) {
                Self::V6(V6Decoder::from_orot3_bytes(bytes.to_vec())?)
            } else if is_v6(head) {
                Self::V6(V6Decoder::load_from_reader(Cursor::new(bytes))?)
            } else {
                Self::V5(OrotAdvisor::load_from_reader(Cursor::new(bytes))?)
            })
        })
    }

    /// `orot/2` 텍스트를 한 줄씩 읽는다. 통째로 메모리에 펴지 않아도 된다.
    pub fn load_from_reader(reader: impl io::BufRead) -> io::Result<Self> {
        guard_load(|| Ok(Self::V6(V6Decoder::load_from_reader(reader)?)))
    }

    pub fn label(&self) -> String {
        each!(self, m => m.model_label())
    }

    pub fn version(&self) -> &str {
        each!(self, m => m.model_version())
    }

    /// 현재 로드된 언어팩 요약 TSV (`lang_id\tversion\tdetail\n...`).
    pub fn active_packs_tsv(&self) -> String {
        match self {
            Self::V6(m) => {
                let mut out = String::new();
                for p in m.active_packs() {
                    let detail = if p.lang_id == "ja" {
                        m.ja_pack()
                            .map(|j| format!("{}개 읽기", j.entry_count()))
                            .unwrap_or_else(|| "꺼짐".into())
                    } else if p.lang_id == "zh" {
                        m.zh_pack()
                            .map(|z| format!("{}개 병음", z.entry_count()))
                            .unwrap_or_else(|| "꺼짐".into())
                    } else if p.has_ctx {
                        "문맥 LM 포함".into()
                    } else {
                        "기본 팩".into()
                    };
                    out.push_str(&format!("{}\t{}\t{}\n", p.lang_id, p.version, detail));
                }
                out
            }
            Self::V5(_) => "ko\tv5\t레거시\nen\tv5\t레거시\n".into(),
        }
    }

    pub fn set_ja_options(&mut self, enabled: bool, auto_convert: bool, en_particle: bool) {
        if let Self::V6(m) = self {
            m.set_ja_options(enabled, auto_convert, en_particle);
        }
    }

    pub fn set_zh_options(&mut self, enabled: bool, auto_convert: bool) {
        if let Self::V6(m) = self {
            m.set_zh_options(enabled, auto_convert);
        }
    }

    pub fn load_personal(&mut self, path: impl AsRef<Path>) -> io::Result<usize> {
        each!(self, m => m.load_personal(path))
    }

    /// 내보낸 파일을 합친다. 이미 있는 말과 상용구는 그대로 둔다.
    pub fn merge_personal(&mut self, path: impl AsRef<Path>) -> io::Result<usize> {
        match self {
            Self::V6(m) => m.merge_personal(path),
            Self::V5(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    /// 사용자가 직접 넣은 말을 많이 쓴 말처럼 다룬다. 한 낱말이 아니면 false.
    pub fn add_word(&mut self, word: &str) -> bool {
        match self {
            Self::V6(m) => m.add_word(word),
            Self::V5(_) => false,
        }
    }

    /// `key`만 치면 `text`로 풀어 쓴다. 빈 `text`는 지우라는 뜻이다.
    pub fn set_snippet(&mut self, key: &str, text: &str) -> bool {
        match self {
            Self::V6(m) if text.is_empty() => m.remove_snippet(key),
            Self::V6(m) => m.add_snippet(key, text),
            Self::V5(_) => false,
        }
    }

    fn has_snippet_text(&self, text: &str) -> bool {
        matches!(self, Self::V6(m) if m.has_snippet_text(text))
    }

    fn snippet(&self, key: &str) -> Option<&str> {
        match self {
            Self::V6(m) => m.snippet(key),
            Self::V5(_) => None,
        }
    }

    pub fn save_personal(&self, path: impl AsRef<Path>) -> io::Result<()> {
        each!(self, m => m.save_personal(path))
    }

    /// `save_personal`이 쓰는 내용. 모델을 붙들지 않고 저장할 때 쓴다.
    pub fn personal_file(&self) -> io::Result<Vec<u8>> {
        each!(self, m => m.personal_file())
    }

    pub fn personal_count(&self) -> usize {
        each!(self, m => m.personal_entry_count())
    }

    pub fn dump_personal(&self) -> String {
        each!(self, m => m.dump_personal_tsv())
    }

    pub fn remove_personal(&mut self, key: &str) -> bool {
        each!(self, m => m.remove_personal_word(key))
    }

    pub fn clear_personal(&mut self) {
        each!(self, m => m.clear_personal())
    }

    /// 자주 쓰는 말을 배우고 쓸지. 꺼도 배운 말은 지우지 않는다.
    pub fn set_learning(&mut self, on: bool) {
        if let Self::V6(m) = self {
            m.set_learning(on);
        }
    }

    pub fn set_decode_mode(&mut self, mode: DecodeMode) {
        if let Self::V6(m) = self {
            m.set_decode_mode(mode);
        }
    }

    pub fn set_mbr_config(&mut self, cfg: MbrConfig) {
        if let Self::V6(m) = self {
            m.set_mbr_config(cfg);
        }
    }

    pub fn load_bayes_weights_file(&mut self, path: impl AsRef<Path>) -> io::Result<usize> {
        match self {
            Self::V6(m) => m.load_bayes_weights_file(path),
            Self::V5(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub fn set_context_lm(&mut self, lm: Option<std::sync::Arc<ContextLm>>) {
        if let Self::V6(m) = self {
            m.set_context_lm(lm);
        }
    }

    pub fn load_context_lm(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        match self {
            Self::V6(m) => m.load_context_lm(path),
            Self::V5(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub fn set_layout(&mut self, layout: Layout) {
        if let Self::V6(m) = self {
            m.set_reader(match layout {
                Layout::Dubeolsik => None,
                Layout::Sebeolsik => Some(|keys| Layout::Sebeolsik.compose(keys)),
                Layout::Sebeolsik390 => Some(|keys| Layout::Sebeolsik390.compose(keys)),
            });
        }
    }

    /// 새 모델을 끝까지 읽은 뒤에만 교체하고, 배운 단어는 옮겨 담는다. 실패하면 기존 모델이 그대로 남는다.
    pub fn reload(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let mut next = Self::load_from_path(path)?;
        match (&mut next, &mut *self) {
            (Self::V5(n), Self::V5(o)) => n.take_personal(o),
            (Self::V6(n), Self::V6(o)) => n.take_personal(o),
            _ => {} // v5와 v6은 학습 형식이 다르다
        }
        *self = next;
        Ok(())
    }
}

/// 코어 엔진에 끼우는 모델 어댑터.
pub struct ModelAdvisor {
    pub model: Option<Model>,
    pub auto_switch: bool,
    pub typo_fix: bool,
    pub electron_one_syllable_safe: bool,
    layout: Layout,
}

impl ModelAdvisor {
    pub fn new(model: Option<Model>) -> Self {
        Self {
            model,
            auto_switch: true,
            typo_fix: true,
            electron_one_syllable_safe: false,
            layout: Layout::default(),
        }
    }

    pub fn reload(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        match self.model.as_mut() {
            Some(m) => m.reload(path)?,
            None => self.model = Some(Model::load_from_path(path)?),
        }
        CoreAdvisor::set_layout(self, self.layout);
        Ok(())
    }

    /// 한자·기호·일본어·중국어(팩 로드 시) 후보들
    pub fn candidates(&self, text: &str) -> Vec<Candidate> {
        let mut out = candidates(text, self.layout);
        if let Some(Model::V6(m)) = self.model.as_ref() {
            for (cand, note) in m.ja_candidates(text).into_iter().chain(m.zh_candidates(text)) {
                if !out.iter().any(|c| c.text == cand) {
                    out.push(Candidate { text: cand, note: note.to_string() });
                }
            }
        }
        out
    }

    fn active(&self) -> bool {
        self.model.is_some() && (self.auto_switch || self.typo_fix)
    }

    fn v6(&self) -> Option<&V6Decoder> {
        match &self.model {
            Some(Model::V6(m)) if self.auto_switch => Some(m),
            _ => None,
        }
    }

    fn query(&mut self, ctx: &CoreContext, word_end: bool) -> Option<CoreSuggestion> {
        if !self.active() {
            return None;
        }
        let model = self.model.as_mut()?;
        let sug = with_ml_ctx(ctx, |ml_ctx| {
            contained(|| {
                each!(model, m => if word_end { m.on_word_end(ml_ctx) } else { m.on_key(ml_ctx) })
            })
        })??;
        self.convert(sug)
    }

    /// 정해진 낱말이 상용구의 줄임말이면 풀어 쓴다. 자동 전환을 꺼도 된다.
    /// 사용자가 직접 등록한 줄임말(예: `ㅈㅅ`)은 ML의 영문 전환보다 우선한다.
    fn expand(&self, keys: &[KeyStroke], mode: Mode, found: Option<CoreSuggestion>) -> Option<CoreSuggestion> {
        let typed = match mode {
            Mode::Korean => self.layout.compose(&keys_to_string(keys)),
            Mode::English => keys_to_string(keys),
        };
        if let Some(text) = self.model.as_ref().and_then(|m| m.snippet(&typed)) {
            return Some(CoreSuggestion { text: text.to_string(), mode, reason: CoreReason::MixedLang, score: 1.0 });
        }
        let word = found.as_ref().map_or(typed, |s| s.text.clone());
        let Some(text) = self.model.as_ref().and_then(|m| m.snippet(&word)) else { return found };
        let mode = found.as_ref().map_or(mode, |s| s.mode);
        Some(CoreSuggestion { text: text.to_string(), mode, reason: CoreReason::MixedLang, score: 1.0 })
    }

    fn convert(&self, sug: MlSuggestion) -> Option<CoreSuggestion> {
        let reason = match sug.reason {
            MlReason::AutoLangSwitch => CoreReason::AutoLangSwitch,
            MlReason::MixedLang => CoreReason::MixedLang,
            MlReason::Choseong => CoreReason::Choseong,
            MlReason::TypoCorrection => CoreReason::TypoCorrection,
        };
        let allowed = match reason {
            CoreReason::TypoCorrection => self.typo_fix,
            _ => self.auto_switch,
        };
        allowed.then(|| CoreSuggestion {
            text: sug.text,
            mode: match sug.mode {
                MlMode::Korean => Mode::Korean,
                MlMode::English => Mode::English,
            },
            reason,
            score: sug.score,
        })
    }
}

fn with_ml_ctx<T>(ctx: &CoreContext, f: impl FnOnce(&MlContext) -> T) -> T {
    let keys: Vec<MlKeyStroke> = ctx
        .keys
        .iter()
        .map(|k| MlKeyStroke::new(k.key, k.shift))
        .collect();
    let prev: Vec<MlPrevWord> = ctx
        .prev_words
        .iter()
        .map(|p| MlPrevWord {
            text: p.text.clone(),
            mode: to_ml_mode(p.mode),
        })
        .collect();
    f(&MlContext {
        keys: &keys,
        mode: to_ml_mode(ctx.mode),
        manual_switch: ctx.manual_switch,
        prev_words: &prev,
        app_profile: match ctx.app_profile {
            AppProfile::Normal => MlAppProfile::Normal,
            AppProfile::Electron => MlAppProfile::Electron,
            AppProfile::Terminal => MlAppProfile::Terminal,
        },
    })
}

/// 모델 패닉은 "제안 없음"으로 끝난다. 입력까지 번지지 않는다.
fn contained<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

fn to_ml_mode(m: Mode) -> MlMode {
    match m {
        Mode::Korean => MlMode::Korean,
        Mode::English => MlMode::English,
    }
}

fn keys_to_string(keys: &[KeyStroke]) -> String {
    keys.iter().map(|k| k.as_english_char()).collect()
}

impl CoreAdvisor for ModelAdvisor {
    fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        if let Some(m) = self.model.as_mut() {
            m.set_layout(layout);
        }
    }

    fn wants_english_preedit(&self) -> bool {
        self.active()
    }

    fn needs_word_preedit(&self) -> bool {
        self.active() && !self.electron_one_syllable_safe
    }

    fn is_ambiguous(&mut self, words: &[Vec<KeyStroke>], ctx: &CoreContext) -> bool {
        // 상용구는 기다리지 않고 바로 푼다
        if words.last().is_some_and(|w| self.expand(w, ctx.mode, None).is_some()) {
            return false;
        }
        let words: Vec<String> = words.iter().map(|w| keys_to_string(w)).collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        self.v6().is_some_and(|m| contained(|| with_ml_ctx(ctx, |c| m.is_ambiguous(&words, c))) == Some(true))
    }

    fn prefers_rolling_tail(&self) -> bool {
        false
    }

    fn merge_stray_space(&self, w0: &[KeyStroke], w1: &[KeyStroke]) -> Option<String> {
        if !self.typo_fix {
            return None;
        }
        let Some(Model::V6(m)) = self.model.as_ref() else { return None };
        let s0 = keys_to_string(w0);
        let s1 = keys_to_string(w1);
        contained(|| m.pure_graph_merge_stray_space(&s0, &s1)).flatten()
    }

    fn on_words_end(&mut self, words: &[Vec<KeyStroke>], ctx: &CoreContext) -> Vec<Option<CoreSuggestion>> {
        let keys: Vec<String> = words.iter().map(|w| keys_to_string(w)).collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let found = self.v6().and_then(|m| contained(|| with_ml_ctx(ctx, |c| m.decide(&keys, c))));
        let mut found = found.map_or(vec![None; words.len()], |v| v.into_iter().map(|s| self.convert(s?)).collect::<Vec<_>>());
        if let (Some(last), Some(keys)) = (found.last_mut(), words.last()) {
            *last = self.expand(keys, ctx.mode, last.take());
        }
        found
    }

    fn identifier_tail(&mut self, keys: &str) -> Option<String> {
        contained(|| self.v6()?.identifier_tail(keys))?
    }

    fn on_key(&mut self, ctx: &CoreContext) -> Option<CoreSuggestion> {
        self.query(ctx, false)
    }

    fn on_word_end(&mut self, ctx: &CoreContext) -> Option<CoreSuggestion> {
        let found = self.query(ctx, true);
        self.expand(ctx.keys, ctx.mode, found)
    }

    fn feedback(&mut self, signal: CoreFeedback) {
        let syllables = !self.needs_word_preedit();
        let Some(model) = self.model.as_mut() else {
            return;
        };
        let sig = match signal {
            // 한 음절씩 내보내는 앱에서는 확정된 글자가 낱말이 아니다
            CoreFeedback::Accepted { .. } if syllables => return,
            // 상용구를 풀어 쓴 글은 친 말이 아니다
            CoreFeedback::Accepted { was_auto_changed: true, ref text, .. } if model.has_snippet_text(text) => return,
            CoreFeedback::Accepted { keys, mode, text, prev, was_auto_changed } => MlFeedback::Accepted {
                keys: keys_to_string(&keys),
                mode: to_ml_mode(mode),
                text,
                prev,
                was_auto_changed,
            },
            CoreFeedback::RevertedByLangKey {
                keys,
                expected_mode,
                ..
            } => MlFeedback::ManualSwitch {
                keys: keys_to_string(&keys),
                target_mode: to_ml_mode(expected_mode),
            },
            CoreFeedback::DeletedAfterAutoChange {
                keys,
                original_mode,
                ..
            } => MlFeedback::Reverted {
                keys: keys_to_string(&keys),
                intended_mode: to_ml_mode(original_mode),
            },
        };
        contained(|| each!(model, m => m.feedback(sig)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orot_core::{KeyEvent, OrotEngine};

    fn shipped() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/model.orot")
    }

    fn type_keys(e: &mut OrotEngine<ModelAdvisor>, s: &str) -> String {
        let mut out = String::new();
        for c in s.chars() {
            let ev = match c {
                ' ' => KeyEvent::Space,
                '|' => KeyEvent::LangSwitch,
                '<' => KeyEvent::Backspace,
                c if c.is_ascii_alphabetic() => KeyEvent::Letter(KeyStroke::new(c, c.is_ascii_uppercase())),
                c => KeyEvent::Punct(c),
            };
            let r = e.handle_key(ev);
            out.push_str(&r.commit.unwrap_or_default());
            if !r.consume_key && c == ' ' {
                out.push(' ');
            }
        }
        out
    }

    /// 쓴 말은 다음 낱말을 칠 때 배우고, 그 전에 지우면 배우지 않는다.
    #[test]
    fn learns_only_words_the_user_keeps() {
        let words = |keys: &str, on: bool, profile: AppProfile| {
            let mut model = Model::load_from_path(shipped()).unwrap();
            model.set_learning(on);
            let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(model)));
            e.set_app_profile(profile);
            type_keys(&mut e, keys);
            e.advisor().model.as_ref().unwrap().dump_personal()
        };
        assert!(!words("dkssud dkssud ", true, AppProfile::Normal).contains("안녕"), "마지막 말은 아직 모른다");
        assert!(words("dkssud dkssud gktpdy ", true, AppProfile::Normal).contains("WORD\t안녕\t2"));
        assert!(!words("dkssud dkssud <gktpdy ", true, AppProfile::Normal).contains("안녕"), "지운 말은 배우지 않는다");
        assert_eq!(words("dkssud dkssud gktpdy ", false, AppProfile::Normal), "", "끄면 배우지 않는다");
        let split = words("roffjrtl|S| roffjrtl|S| dkssud ", true, AppProfile::Normal);
        assert!(split.contains("WORD\t갤럭시s\t2"), "한/영 키로 나눠 친 말도 한 낱말이다: {split}");
        let fixed = words("dir <<dkssud dir <<dkssud dir ", true, AppProfile::Normal);
        assert!(fixed.contains("안녕\t2"), "다 지우고 다시 친 말은 배운다: {fixed}");
        let piece = words("dkssudgktpdh <<dy dkssudgktpdh <<dy dkssud ", true, AppProfile::Normal);
        assert!(!piece.contains("요"), "이어 친 조각은 배우지 않는다: {piece}");
        assert_eq!(words("dkssud dkssud gktpdy ", true, AppProfile::Terminal), "", "터미널에서는 배우지 않는다");
    }

    /// 모든 플랫폼이 공유하는 기본 동작 시나리오.
    #[test]
    fn shipped_model_scenarios() {
        for (keys, want) in [("dkssud ", "안녕 "), ("prdmf dhffuTek ", "pr을 올렸다 "), ("|hello ", "hello ")] {
            let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(
                Model::load_from_path(shipped()).unwrap(),
            )));
            assert_eq!(type_keys(&mut e, keys), want, "{keys}");
        }
    }

    #[test]
    fn snippets_expand_at_word_end() {
        for (auto, layout, keys, want) in [
            (true, Layout::Dubeolsik, "wt addr. dkssud wt ", "죄송합니다 서울시 중구. 안녕 죄송합니다 "),
            (true, Layout::Sebeolsik, "ln addr. jfshea ln ", "죄송합니다 서울시 중구. 안녕 죄송합니다 "),
            // 수동 모드의 영문은 앱이 직접 받으므로 한글 줄임말만 된다
            (false, Layout::Dubeolsik, "wt dkssud wt ", "죄송합니다 안녕 죄송합니다 "),
        ] {
            let mut m = Model::load_from_path(shipped()).unwrap();
            assert!(m.set_snippet("ㅈㅅ", "죄송합니다") && m.set_snippet("Addr", "서울시 중구"));
            let mut a = ModelAdvisor::new(Some(m));
            (a.auto_switch, a.typo_fix) = (auto, auto);
            let mut e = OrotEngine::with_advisor(a);
            e.set_layout(layout);
            let got = type_keys(&mut e, keys) + &e.force_commit().commit.unwrap_or_default();
            assert_eq!(got, want, "{auto} {layout:?}");
            let m = e.advisor_mut().model.as_mut().unwrap();
            assert!(m.set_snippet("ㅈㅅ", "") && !m.set_snippet("ㅈㅅ", ""));
        }
    }

    /// 세벌식은 글쇠만 다르다. 한/영 판단은 두벌식과 같은 모델이 한다.
    #[test]
    fn sebeolsik_uses_the_same_model() {
        for (keys, want) in [
            ("|jfshea ", "안녕 "),
            ("hello ", "hello "),
            ("githubjcnt jvwye2uf ", "github에서 올렸다 "),
            ("|kf3hduf ", "갑니다 "),
            ("|2026 ", "2026 "),
            ("KHKUhes ", "2026년 "),
            ("I was ", "I was "),
        ] {
            let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(Model::load_from_path(shipped()).unwrap())));
            e.set_layout(Layout::Sebeolsik);
            if keys.starts_with('|') {
                // 방금 누른 한/영 키가 아니라 전부터 영어 모드였던 것
                e.set_mode(Mode::English);
                e.force_commit();
            }
            // 모델을 갈아 끼워도 자판은 그대로다
            e.advisor_mut().reload(shipped()).unwrap();
            let got = type_keys(&mut e, keys.trim_start_matches('|')) + &e.force_commit().commit.unwrap_or_default();
            assert_eq!(got, want, "{keys}");
        }
    }

    /// 관사 a는 혼자서는 ㅁ으로 남고, 다음 어절이 영어면 함께 바뀐다.
    #[test]
    fn one_letter_word_waits_for_the_next_word() {
        let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(Model::load_from_path(shipped()).unwrap())));
        assert_eq!(type_keys(&mut e, "a "), "");
        assert_eq!(e.current_preedit(), "ㅁ ");
        assert_eq!(type_keys(&mut e, "book "), "a book ");
        // 미뤄 둔 채 한영 키를 누르면 보이던 모드가 뒤집힌다
        let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(Model::load_from_path(shipped()).unwrap())));
        type_keys(&mut e, "a ");
        assert_eq!(e.current_preedit(), "ㅁ ");
        type_keys(&mut e, "|");
        assert_eq!(e.mode(), Mode::English);
        // 앱이 조합을 스스로 끝냈으면 글자는 이미 앱에 있다. 미뤄 둔 어절이 다시 나오면 안 된다
        let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(Model::load_from_path(shipped()).unwrap())));
        type_keys(&mut e, "a ");
        e.abandon();
        assert!(!e.is_composing());
        assert_eq!(e.force_commit().commit, None);
    }

    #[test]
    fn typing_and_lang_switch_work_without_a_model() {
        let mut e = OrotEngine::with_advisor(ModelAdvisor::new(None));
        assert_eq!(type_keys(&mut e, "dkssud |"), "안녕 ");
        assert_eq!(e.mode(), Mode::English);
        type_keys(&mut e, "|");
        assert_eq!(type_keys(&mut e, "rk "), "가 ");
    }

    #[test]
    fn hot_swap_keeps_learned_words_and_survives_bad_files() {
        let mut m = Model::load_from_path(shipped()).unwrap();
        let sig = MlFeedback::Reverted {
            keys: "dkssud".into(),
            intended_mode: MlMode::English,
        };
        each!(&mut m, d => d.feedback(sig));
        let before = m.personal_count();
        assert!(before >= 1);
        m.reload(shipped()).unwrap();
        assert_eq!(m.personal_count(), before, "핫스왑이 배운 단어를 지웠다");

        let bad = std::env::temp_dir().join(format!("orot_bad_{}.orot", std::process::id()));
        for body in [&b""[..], b"OROT3BIN", b"OROT3BIN\x02\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff"] {
            std::fs::write(&bad, body).unwrap();
            assert!(m.reload(&bad).is_err());
        }
        let _ = std::fs::remove_file(&bad);
        assert_eq!(m.personal_count(), before);
    }

    /// 무작위 입력 20만 개: 패닉이 없고 한영 키는 언제나 모드를 뒤집어야 한다.
    #[test]
    fn random_keys_never_break_typing_or_lang_switch() {
        let model = Model::load_from_path(shipped()).unwrap();
        let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(model)));
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for i in 0..200_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let r = (seed >> 32) as u32;
            let ev = match r % 40 {
                0..=25 => KeyEvent::Letter(KeyStroke::new(
                    (b'a' + (r % 26) as u8) as char,
                    r & 0x1000 != 0,
                )),
                26..=28 => KeyEvent::Space,
                29 | 30 => KeyEvent::Backspace,
                31 => KeyEvent::Enter,
                32 => KeyEvent::Tab,
                33 => KeyEvent::Escape,
                34 => KeyEvent::NavOrBoundary,
                35 => KeyEvent::ForcedPunct('`'),
                36 | 37 => KeyEvent::Punct(b"-'_/@.:1"[(r >> 8) as usize % 8] as char),
                _ => KeyEvent::LangSwitch,
            };
            let before = e.mode();
            let out = e.handle_key(ev);
            if ev == KeyEvent::LangSwitch {
                assert_ne!(out.mode, before, "한영전환 실패 (키 {i})");
                assert!(out.consume_key);
            }
        }
    }

    #[test]
    fn pure_graph_engine_real_ime_checks() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/packs");
        if !dir.join("ko.opack").is_file() {
            return;
        }
        // 1) 기본 한영전환 + 오타 교정 + 누락 복원 + 1글자 보호 (Rolling Tail은 Enter/경계에서 확정)
        let model = Model::load_from_path(&dir).unwrap();
        let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(model)));
        assert_eq!(type_keys(&mut e, "hello\n"), "hello\n");
        e.set_mode(Mode::Korean);
        assert_eq!(type_keys(&mut e, "d\n"), "ㅇ\n");
        assert_eq!(type_keys(&mut e, "rkatgkqslek\n"), "감사합니다\n");
        assert_eq!(type_keys(&mut e, "Rustdptj\n"), "Rust에서\n");
        assert_eq!(type_keys(&mut e, "roffjrtlS\n"), "갤럭시S\n");
        // 정상 2어절 보호
        assert_eq!(type_keys(&mut e, "dhsmf skfTl\n"), "오늘 날씨\n");

        // 2) 오타 교정 끄기(typo_fix=false)가 실제로 작동해야 한다
        let model2 = Model::load_from_path(&dir).unwrap();
        let mut adv2 = ModelAdvisor::new(Some(model2));
        adv2.typo_fix = false;
        let mut e2 = OrotEngine::with_advisor(adv2);
        assert_eq!(type_keys(&mut e2, "rkatgkqslek\n"), "감ㅅ합니다\n");

        // 3) 세벌식 레이아웃에서 두벌식 오타 레인이 개입하지 않고 한글/영문 전환이 정상 동작
        let model3 = Model::load_from_path(&dir).unwrap();
        let mut e3 = OrotEngine::with_advisor(ModelAdvisor::new(Some(model3)));
        e3.set_layout(Layout::Sebeolsik);
        assert_eq!(type_keys(&mut e3, "hello\n"), "hello\n");

        // 4) 핫스왑(packs -> packs_graph) 시 배운 단어 유지
        let mut m = Model::load_from_path(shipped()).unwrap();
        let sig = MlFeedback::Reverted {
            keys: "ebs".into(),
            intended_mode: MlMode::Korean,
        };
        each!(&mut m, d => d.feedback(sig));
        let before = m.personal_count();
        assert!(before >= 1);
        m.reload(&dir).unwrap();
        assert_eq!(m.personal_count(), before, "PureGraph 핫스왑이 배운 단어를 지웠다");
    }
}
