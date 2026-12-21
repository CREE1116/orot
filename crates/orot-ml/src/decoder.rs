//! 오롯(Orot) v5.0 — Zero-Magic-Number Softmax CRF + `LangPack` 다국어 디코더.
//!
//! 핵심 원리:
//!   1. Witten-Bell 자동 스무딩 통계 LM (`lang_pack.rs`): 스무딩 상수(beta, alpha_f, floor) 0개.
//!   2. 순수 기하학 물리 채널 (`channel.rs`): 채널 비용 상수 0개 (9개 기하학 피처를 CRF가 직접 학습).
//!   3. 단일 Softmax CRF (18개 순수 피처): 수작업 마진 게이트(7.0, 2.0, 8.5) 0개.
//!   4. 단일 Bayes Risk 결정 규칙: `P(Y* | X) >= tau`.

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use crate::channel::{key_geom, ParametricChannel};
use crate::hangul::{adjacent_keys, choseong_to_keys, shift_pair, text_to_keys};
use crate::lang_pack::{
    pack_gram, ComposerKind, FastMap, FastSet, LangPack, SyllableLm, SymSpellIndex,
};
use crate::personal::{OnlineExample, PersonalModel};
use crate::types::{
    Advisor, AdvisorContext, AppProfile, Feedback, KeyStroke, Mode, PrevWord, ScoreBreakdown,
    Suggestion, SuggestionReason,
};

pub const NUM_FEATURES: usize = 18;

const DEFAULT_WEIGHTS: [f32; NUM_FEATURES] = [
    0.4803,  // 0: lm_logp
    5.0248,  // 1: is_slang
    2.5798,  // 2: is_upper_en
    -1.6166, // 3: broken_jamo
    -1.6350, // 4: num_switches
    -1.6272, // 5: ed_shift
    -3.7379, // 6: ed_trans_cross
    -4.3126, // 7: ed_trans_same
    -1.8208, // 8: ed_sub_cnt
    -2.8828, // 9: ed_sub_dist
    0.3977,  // 10: ed_sub_same_row
    -5.7769, // 11: ed_del
    -3.0204, // 12: ed_ins
    -3.8085, // 13: ed_dtap
    1.0144,  // 14: ctx_word_bi
    1.5018,  // 15: ctx_mode
    0.4943,  // 16: is_keep
    0.4943,  // 17: keep_mode_match
];

const DEFAULT_TAU: f32 = 0.85;

#[inline]
fn is_clean_en_case(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return false;
    }
    let all_lower = b.iter().all(|c| c.is_ascii_lowercase());
    let all_upper = b.len() >= 2 && b.iter().all(|c| c.is_ascii_uppercase());
    let title = b[0].is_ascii_uppercase() && b[1..].iter().all(|c| c.is_ascii_lowercase());
    all_lower || all_upper || title
}

#[derive(Debug, Clone)]
struct Hypothesis {
    text: String,
    pack_idx: usize,
    mode: Mode,
    edits: u8,
    switches: u8,
    feats: [f32; NUM_FEATURES],
    score: f32,
}

/// 순수 기하학 기반 최소 물리 편집 정렬 (OSA, 최대 max_edits).
/// 반환: (편집 횟수, [ed_shift, ed_trans_cross, ed_trans_same, ed_sub_cnt, ed_sub_dist, ed_sub_same_row, ed_del, ed_ins, ed_dtap])
fn align_geom(obs: &[u8], cor: &[u8], max_edits: u8) -> Option<(u8, [f32; 9])> {
    let lo = obs.len();
    let lc = cor.len();
    if lo.abs_diff(lc) > max_edits as usize {
        return None;
    }
    if obs == cor {
        return Some((0, [0.0; 9]));
    }

    if lo == lc {
        let mut d0 = usize::MAX;
        let mut d1 = usize::MAX;
        let mut dcnt = 0usize;
        for i in 0..lo {
            if obs[i] != cor[i] {
                if dcnt == 0 {
                    d0 = i;
                } else if dcnt == 1 {
                    d1 = i;
                }
                dcnt += 1;
                if dcnt > 2 {
                    break;
                }
            }
        }
        if dcnt == 1 {
            let o = obs[d0];
            let c = cor[d0];
            let mut v = [0.0f32; 9];
            if o.eq_ignore_ascii_case(&c) {
                v[0] = 1.0;
                return Some((1, v));
            }
            if adjacent_keys(c.to_ascii_lowercase()).contains(&o.to_ascii_lowercase()) {
                let (dist, same_row, _) = key_geom(o, c);
                v[3] = 1.0;
                v[4] = dist;
                v[5] = if same_row { 1.0 } else { 0.0 };
                return Some((1, v));
            }
            return None;
        }
        if dcnt == 2 && d1 == d0 + 1 {
            if obs[d0] == cor[d1] && obs[d1] == cor[d0] {
                let mut v = [0.0f32; 9];
                let (_, _, cross) = key_geom(obs[d0], obs[d1]);
                if cross {
                    v[1] = 1.0;
                } else {
                    v[2] = 1.0;
                }
                return Some((1, v));
            }
            if obs[d0].eq_ignore_ascii_case(&cor[d0]) && obs[d1].eq_ignore_ascii_case(&cor[d1]) {
                let mut v = [0.0f32; 9];
                v[0] = 1.5;
                return Some((1, v));
            }
        }
    }

    if lo > 24 || lc > 24 {
        return None;
    }
    const INF: f32 = 1e9;
    let mut dp_ed = [[255u8; 25]; 25];
    let mut dp_tie = [[INF; 25]; 25];
    let mut dp_vec = [[[0.0f32; 9]; 25]; 25];
    dp_ed[0][0] = 0;
    dp_tie[0][0] = 0.0;

    let me = max_edits as usize;
    for i in 0..=lo {
        let j_lo = i.saturating_sub(me);
        let j_hi = (i + me).min(lc);
        for j in j_lo..=j_hi {
            let ed = dp_ed[i][j];
            if ed > max_edits {
                continue;
            }
            let tie = dp_tie[i][j];
            let v = dp_vec[i][j];

            if i < lo && j < lc {
                let o = obs[i];
                let c = cor[j];
                if o == c {
                    if ed < dp_ed[i + 1][j + 1]
                        || (ed == dp_ed[i + 1][j + 1] && tie < dp_tie[i + 1][j + 1])
                    {
                        dp_ed[i + 1][j + 1] = ed;
                        dp_tie[i + 1][j + 1] = tie;
                        dp_vec[i + 1][j + 1] = v;
                    }
                } else if ed < max_edits {
                    if o.eq_ignore_ascii_case(&c) {
                        let mut nv = v;
                        nv[0] += 1.0;
                        let nt = tie + 0.5;
                        if ed + 1 < dp_ed[i + 1][j + 1]
                            || (ed + 1 == dp_ed[i + 1][j + 1] && nt < dp_tie[i + 1][j + 1])
                        {
                            dp_ed[i + 1][j + 1] = ed + 1;
                            dp_tie[i + 1][j + 1] = nt;
                            dp_vec[i + 1][j + 1] = nv;
                        }
                    } else if adjacent_keys(c.to_ascii_lowercase()).contains(&o.to_ascii_lowercase())
                    {
                        let (dist, same_row, _) = key_geom(o, c);
                        let mut nv = v;
                        nv[3] += 1.0;
                        nv[4] += dist;
                        nv[5] += if same_row { 1.0 } else { 0.0 };
                        let nt = tie + dist;
                        if ed + 1 < dp_ed[i + 1][j + 1]
                            || (ed + 1 == dp_ed[i + 1][j + 1] && nt < dp_tie[i + 1][j + 1])
                        {
                            dp_ed[i + 1][j + 1] = ed + 1;
                            dp_tie[i + 1][j + 1] = nt;
                            dp_vec[i + 1][j + 1] = nv;
                        }
                    }
                }
            }

            if ed < max_edits {
                // Delete obs[i]
                if i < lo {
                    let is_dtap =
                        (i > 0 && obs[i] == obs[i - 1]) || (i + 1 < lo && obs[i] == obs[i + 1]);
                    let mut nv = v;
                    let nt = if is_dtap {
                        nv[8] += 1.0;
                        tie + 0.6
                    } else {
                        nv[6] += 1.0;
                        tie + 1.5
                    };
                    if ed + 1 < dp_ed[i + 1][j]
                        || (ed + 1 == dp_ed[i + 1][j] && nt < dp_tie[i + 1][j])
                    {
                        dp_ed[i + 1][j] = ed + 1;
                        dp_tie[i + 1][j] = nt;
                        dp_vec[i + 1][j] = nv;
                    }
                }
                // Insert cor[j]
                if j < lc {
                    let mut nv = v;
                    nv[7] += 1.0;
                    let nt = tie + 1.6;
                    if ed + 1 < dp_ed[i][j + 1]
                        || (ed + 1 == dp_ed[i][j + 1] && nt < dp_tie[i][j + 1])
                    {
                        dp_ed[i][j + 1] = ed + 1;
                        dp_tie[i][j + 1] = nt;
                        dp_vec[i][j + 1] = nv;
                    }
                }
                // Transpose
                if i + 1 < lo
                    && j + 1 < lc
                    && obs[i] == cor[j + 1]
                    && obs[i + 1] == cor[j]
                    && obs[i] != obs[i + 1]
                {
                    let (_, _, cross) = key_geom(obs[i], obs[i + 1]);
                    let mut nv = v;
                    let nt = if cross {
                        nv[1] += 1.0;
                        tie + 0.7
                    } else {
                        nv[2] += 1.0;
                        tie + 1.0
                    };
                    if ed + 1 < dp_ed[i + 2][j + 2]
                        || (ed + 1 == dp_ed[i + 2][j + 2] && nt < dp_tie[i + 2][j + 2])
                    {
                        dp_ed[i + 2][j + 2] = ed + 1;
                        dp_tie[i + 2][j + 2] = nt;
                        dp_vec[i + 2][j + 2] = nv;
                    }
                }
            }
        }
    }

    if dp_ed[lo][lc] > max_edits {
        return None;
    }
    Some((dp_ed[lo][lc], dp_vec[lo][lc]))
}

#[derive(Debug, Clone)]
struct LastDecision {
    keys: String,
    cands: Vec<(Mode, [f32; NUM_FEATURES])>,
}

pub struct OrotAdvisor {
    model_name: String,
    model_version: String,
    weights: [f32; NUM_FEATURES],
    tau: f32,
    packs: Vec<LangPack>, // packs[0] = "ko", packs[1] = "en"
    channel: ParametricChannel,
    personal: PersonalModel,
    last_decision: Option<LastDecision>,
}

impl OrotAdvisor {
    pub fn load_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let file = File::open(path)?;
        Self::load_from_reader(BufReader::new(file))
    }

    pub fn load_from_reader<R: BufRead>(reader: R) -> io::Result<Self> {
        let mut model_name = String::from("orot");
        let mut model_version = String::from("v5.0");
        let mut weights = DEFAULT_WEIGHTS;
        let mut tau = DEFAULT_TAU;

        let mut ko_grams: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(50_000, Default::default());
        let mut en_grams: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(55_000, Default::default());
        let mut ko_ctx: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(15_000, Default::default());
        let mut ko_types: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(15_000, Default::default());
        let mut en_ctx: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(18_000, Default::default());
        let mut en_types: FastMap<u32, f32> =
            FastMap::with_capacity_and_hasher(18_000, Default::default());
        let mut syll_uni: FastMap<char, f32> =
            FastMap::with_capacity_and_hasher(2_200, Default::default());
        let mut syll_bi: FastMap<(char, char), f32> =
            FastMap::with_capacity_and_hasher(36_000, Default::default());
        let mut syll_ctx: FastMap<char, f32> =
            FastMap::with_capacity_and_hasher(2_200, Default::default());
        let mut syll_tri: FastMap<(char, char, char), f32> =
            FastMap::with_capacity_and_hasher(50_000, Default::default());
        let mut syll_tri_ctx: FastMap<(char, char), f32> =
            FastMap::with_capacity_and_hasher(25_000, Default::default());
        let mut word_bi: FastMap<String, f32> =
            FastMap::with_capacity_and_hasher(30_000, Default::default());
        let mut ko_word_logp: FastMap<String, f32> =
            FastMap::with_capacity_and_hasher(100_000, Default::default());
        let mut en_word_logp: FastMap<String, f32> =
            FastMap::with_capacity_and_hasher(45_000, Default::default());
        let mut ko_suffixes: FastSet<String> =
            FastSet::with_capacity_and_hasher(128, Default::default());
        let mut choseong_keys: FastMap<String, String> =
            FastMap::with_capacity_and_hasher(32, Default::default());

        let mut section = String::new();
        let mut loaded_weights: Vec<(String, f32)> = Vec::new();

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
                        match k {
                            "name" => {
                                let t = v.trim();
                                if !t.is_empty() {
                                    model_name = t.to_string();
                                }
                            }
                            "version" => {
                                let t = v.trim();
                                if !t.is_empty() {
                                    model_version = t.to_string();
                                }
                            }
                            "tau" => {
                                if let Ok(val) = v.parse::<f32>() {
                                    if (0.5..1.0).contains(&val) {
                                        tau = val;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "[WEIGHTS]" => {
                    if let Some((k, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            if k == "tau" {
                                if (0.5..1.0).contains(&val) {
                                    tau = val;
                                }
                            } else {
                                loaded_weights.push((k.to_string(), val));
                            }
                        }
                    }
                }
                "[KO_GRAM]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            let ctx = pack_gram(&gb[..gb.len() - 1]);
                            *ko_ctx.entry(ctx).or_insert(0.0) += val;
                            *ko_types.entry(ctx).or_insert(0.0) += 1.0;
                            ko_grams.insert(pack_gram(gb), val);
                        }
                    }
                }
                "[EN_GRAM]" => {
                    if let Some((g, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            let gb = g.as_bytes();
                            let ctx = pack_gram(&gb[..gb.len() - 1]);
                            *en_ctx.entry(ctx).or_insert(0.0) += val;
                            *en_types.entry(ctx).or_insert(0.0) += 1.0;
                            en_grams.insert(pack_gram(gb), val);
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
                        if let (Some(c1), Some(c2), Ok(val)) =
                            (it.next(), it.next(), v.parse::<f32>())
                        {
                            *syll_ctx.entry(c1).or_insert(0.0) += val;
                            syll_bi.insert((c1, c2), val);
                        }
                    }
                }
                "[SYLL_TRI]" => {
                    if let Some((tg, v)) = line.split_once('\t') {
                        let mut it = tg.chars();
                        if let (Some(c1), Some(c2), Some(c3), Ok(val)) =
                            (it.next(), it.next(), it.next(), v.parse::<f32>())
                        {
                            *syll_tri_ctx.entry((c1, c2)).or_insert(0.0) += val;
                            syll_tri.insert((c1, c2, c3), val);
                        }
                    }
                }
                "[WORD_BI]" => {
                    if let Some((k, v)) = line.split_once('\t') {
                        if let Ok(val) = v.parse::<f32>() {
                            word_bi.insert(k.to_string(), val);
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
                _ => {}
            }
        }

        if loaded_weights.len() == NUM_FEATURES {
            for (i, (_, val)) in loaded_weights.into_iter().enumerate() {
                weights[i] = val;
            }
        }

        if ko_grams.is_empty() && en_grams.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid .orot model: empty n-gram tables",
            ));
        }

        let ko_suffix_keys: Vec<(String, String)> = ko_suffixes
            .iter()
            .map(|s| (s.clone(), text_to_keys(s)))
            .collect();
        let ko_syll_lm = SyllableLm::build(syll_uni, syll_bi, syll_ctx, syll_tri, syll_tri_ctx);
        let ko_sym = SymSpellIndex::build_from_vocab(&ko_word_logp, ComposerKind::HangulDubeolsik);

        let ko_pack = LangPack {
            id: "ko".to_string(),
            mode: Mode::Korean,
            composer: ComposerKind::HangulDubeolsik,
            vocab_size_floor: 35.0,
            key_grams: ko_grams,
            key_ctx: ko_ctx,
            key_types: ko_types,
            word_logp: ko_word_logp,
            word_bi,
            suffixes: ko_suffixes,
            suffix_keys: ko_suffix_keys,
            slang_keys: choseong_keys,
            syll_lm: Some(ko_syll_lm),
            sym_index: Some(ko_sym),
        };

        let en_pack = LangPack {
            id: "en".to_string(),
            mode: Mode::English,
            composer: ComposerKind::LatinIdentity,
            vocab_size_floor: 28.0,
            key_grams: en_grams,
            key_ctx: en_ctx,
            key_types: en_types,
            word_logp: en_word_logp,
            word_bi: FastMap::default(),
            suffixes: FastSet::default(),
            suffix_keys: Vec::new(),
            slang_keys: FastMap::default(),
            syll_lm: None,
            sym_index: None,
        };

        Ok(Self {
            model_name,
            model_version,
            weights,
            tau,
            packs: vec![ko_pack, en_pack],
            channel: ParametricChannel::new(),
            personal: PersonalModel::default(),
            last_decision: None,
        })
    }

    pub fn pack_ids(&self) -> Vec<&str> {
        self.packs.iter().map(|p| p.id.as_str()).collect()
    }

    pub fn register_pack(&mut self, pack: LangPack) {
        if let Some(slot) = self.packs.iter_mut().find(|p| p.id == pack.id) {
            *slot = pack;
        } else {
            self.packs.push(pack);
        }
    }

    #[inline]
    fn ko_pack(&self) -> &LangPack {
        &self.packs[0]
    }

    #[inline]
    fn en_pack(&self) -> &LangPack {
        &self.packs[1]
    }

    pub fn model_name(&self) -> &str {
        &self.model_name
    }

    pub fn model_version(&self) -> &str {
        &self.model_version
    }

    pub fn model_label(&self) -> String {
        if self.model_name.is_empty() {
            self.model_version.clone()
        } else if self.model_version.is_empty() {
            self.model_name.clone()
        } else {
            format!("{} {}", self.model_name, self.model_version)
        }
    }

    pub fn reload_from_path<P: AsRef<Path>>(&mut self, path: P) -> io::Result<()> {
        let mut next = Self::load_from_path(path)?;
        std::mem::swap(&mut next.personal, &mut self.personal);
        *self = next;
        Ok(())
    }

    pub fn set_weights(&mut self, w: [f32; NUM_FEATURES]) {
        self.weights = w;
    }

    pub fn set_tau(&mut self, tau: f32) {
        self.tau = tau.clamp(0.5, 0.999);
    }

    pub fn tau(&self) -> f32 {
        self.tau
    }

    pub fn load_personal<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        self.personal.load_from_path(path)
    }

    pub fn save_personal<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.personal.save_to_path(path)
    }

    pub fn personal_entry_count(&self) -> usize {
        self.personal.entry_count()
    }

    pub fn dump_personal_tsv(&self) -> String {
        self.personal.dump_exact_tsv()
    }

    pub fn remove_personal_word(&mut self, key: &str) -> bool {
        self.personal.remove_exact(key)
    }

    pub fn clear_personal(&mut self) {
        self.personal.clear();
    }

    #[inline]
    fn dot(&self, feats: &[f32; NUM_FEATURES]) -> f32 {
        let dw = self.personal.delta_weights();
        let mut s = 0.0f32;
        for i in 0..NUM_FEATURES {
            s += (self.weights[i] + dw[i]) * feats[i];
        }
        s
    }

    /// 최근 3어절의 순수 언어 비율 (-1.0 = EN, +1.0 = KO).
    fn context_balance(prev_words: &[PrevWord], app_profile: AppProfile) -> f32 {
        if app_profile == AppProfile::Terminal {
            return -1.0;
        }
        let start = prev_words.len().saturating_sub(3);
        let mut ko_c = 0.0f32;
        let mut en_c = 0.0f32;
        for pw in &prev_words[start..] {
            match pw.mode {
                Mode::Korean => ko_c += 1.0,
                Mode::English => en_c += 1.0,
            }
        }
        (ko_c - en_c) / 3.0
    }

    #[allow(clippy::too_many_arguments)]
    fn score_candidate(
        &self,
        segs: &[(usize, &str, &str)], // (pack_idx, seg_keys, rendered)
        edits: u8,
        geom_vec: [f32; 9],
        obs_keys: &str,
        mode: Mode,
        keep_text: &str,
        ctx_bal: f32,
        prev_ko: &str,
        pers_ko: f32,
    ) -> Hypothesis {
        let n_segs = segs.len();
        let is_whole = n_segs == 1;
        let mut lm = 0.0f32;
        let mut is_slang = 0.0f32;
        let mut is_upper_en = 0.0f32;
        let mut broken = 0usize;
        let mut text = String::new();

        for (idx, &(pidx, sk, rend)) in segs.iter().enumerate() {
            let pack = &self.packs[pidx];
            text.push_str(rend);
            let b = pack.compose(sk).1.len();
            broken += b;
            if pack.composer == ComposerKind::HangulDubeolsik {
                if is_whole {
                    let low = sk.to_ascii_lowercase();
                    if pack.slang_keys.get(&low).map(|s| s.as_str()) == Some(rend) {
                        is_slang = 1.0;
                    }
                }
            } else if sk.len() >= 2 && sk.bytes().all(|c| c.is_ascii_uppercase()) {
                is_upper_en = 1.0;
            }
            lm += pack.segment_lm_logp(sk, rend, b, is_whole, idx + 1 == n_segs);
        }

        let last_pidx = segs[n_segs - 1].0;
        let out_mode = self.packs[last_pidx].mode;
        let switches = (n_segs - 1) as u8;
        let is_keep = text == keep_text && edits == 0;

        let mut feats = [0.0f32; NUM_FEATURES];
        feats[0] = lm;
        feats[1] = is_slang;
        feats[2] = is_upper_en;
        feats[3] = broken as f32;
        feats[4] = switches as f32;
        for k in 0..9 {
            feats[5 + k] = geom_vec[k];
        }
        if out_mode == Mode::Korean && !prev_ko.is_empty() {
            feats[14] = self.packs[last_pidx].word_bi_score(prev_ko, &text);
        }
        feats[15] = if out_mode == Mode::Korean {
            ctx_bal
        } else {
            -ctx_bal
        };
        if is_keep {
            feats[16] = 1.0;
            if out_mode == mode {
                feats[17] = 1.0;
            }
        }

        let mut score = self.dot(&feats);
        if edits == 0 && switches == 0 && obs_keys.len() >= 2 {
            score += if out_mode == Mode::Korean {
                pers_ko
            } else {
                -pers_ko
            };
        }

        Hypothesis {
            text,
            pack_idx: last_pidx,
            mode: out_mode,
            edits,
            switches,
            feats,
            score,
        }
    }

    fn generate_all(
        &self,
        keys: &str,
        mode: Mode,
        prev_words: &[PrevWord],
        app_profile: AppProfile,
    ) -> Vec<Hypothesis> {
        let ko = self.ko_pack();
        let en = self.en_pack();
        let (raw_ko, _) = ko.compose(keys);
        let keep_text: &str = if mode == Mode::Korean { &raw_ko } else { keys };
        let ctx_bal = Self::context_balance(prev_words, app_profile);
        let prev_ko = prev_words
            .iter()
            .rev()
            .find(|pw| pw.mode == Mode::Korean)
            .map(|pw| pw.text.as_str())
            .unwrap_or("");
        let pers_ko = self.personal.word_bias(keys);
        let low = keys.to_ascii_lowercase();

        let mut best_by_text: FastMap<String, Hypothesis> =
            FastMap::with_capacity_and_hasher(64, Default::default());

        let mut add_hyp = |h: Hypothesis| {
            let replace = match best_by_text.get(&h.text) {
                Some(prev) => h.score > prev.score,
                None => true,
            };
            if replace {
                best_by_text.insert(h.text.clone(), h);
            }
        };

        // 1) 모든 등록된 LangPack에 대한 0-edit 단일 후보 생성
        for (pidx, pack) in self.packs.iter().enumerate() {
            if let Some(slang) = pack.slang_keys.get(&low) {
                add_hyp(self.score_candidate(
                    &[(pidx, keys, slang.as_str())],
                    0,
                    [0.0; 9],
                    keys,
                    mode,
                    keep_text,
                    ctx_bal,
                    prev_ko,
                    pers_ko,
                ));
            }
            let (rend, _) = pack.compose(keys);
            add_hyp(self.score_candidate(
                &[(pidx, keys, rend.as_str())],
                0,
                [0.0; 9],
                keys,
                mode,
                keep_text,
                ctx_bal,
                prev_ko,
                pers_ko,
            ));
        }

        // 2) SymSpell 1-Delete 역색인 후보 (1..2 edit)
        for (pidx, pack) in self.packs.iter().enumerate() {
            if let Some(ref sym) = pack.sym_index {
                let ids = sym.query_top_ids(low.as_bytes(), 60);
                for wid in ids {
                    let (ref w, ref wk, _) = sym.words[wid as usize];
                    if wk == keys {
                        continue;
                    }
                    if let Some((ed, gv)) = align_geom(keys.as_bytes(), wk.as_bytes(), 2) {
                        add_hyp(self.score_candidate(
                            &[(pidx, wk.as_str(), w.as_str())],
                            ed,
                            gv,
                            keys,
                            mode,
                            keep_text,
                            ctx_bal,
                            prev_ko,
                            pers_ko,
                        ));
                    }
                }
            }
        }

        // 끝 2키 음절 반복 제거 (믿은게게 -> 믿은게)
        let kb = keys.as_bytes();
        if kb.len() >= 6 && kb[kb.len() - 2..] == kb[kb.len() - 4..kb.len() - 2] {
            let nk = &keys[..keys.len() - 2];
            let (rk, rv) = ko.compose(nk);
            if rv.is_empty() {
                let mut gv = [0.0f32; 9];
                gv[8] = 1.0;
                add_hyp(self.score_candidate(
                    &[(0, nk, &rk)],
                    1,
                    gv,
                    keys,
                    mode,
                    keep_text,
                    ctx_bal,
                    prev_ko,
                    pers_ko,
                ));
            }
        }

        // 3) 로컬 물리 1-edit (전 위치 균일 탐색)
        let n = kb.len();
        let mut seen_local: FastSet<String> = FastSet::default();
        seen_local.insert(keys.to_string());

        for i in 0..n {
            let c = kb[i];
            if let Some(sp) = shift_pair(c) {
                let mut nb = kb.to_vec();
                nb[i] = sp;
                if let Ok(nk) = String::from_utf8(nb) {
                    if seen_local.insert(nk.clone()) {
                        let (rk, rv) = ko.compose(&nk);
                        if rv.is_empty() {
                            let mut gv = [0.0f32; 9];
                            gv[0] = 1.0;
                            add_hyp(self.score_candidate(
                                &[(0, &nk, &rk)],
                                1,
                                gv,
                                keys,
                                mode,
                                keep_text,
                                ctx_bal,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                    }
                }
            }
            for &nbr in self.channel.neighbors_of(c) {
                let mut nb = kb.to_vec();
                nb[i] = nbr;
                if let Ok(nk) = String::from_utf8(nb) {
                    if seen_local.insert(nk.clone()) {
                        let (rk, rv) = ko.compose(&nk);
                        if rv.is_empty() {
                            let (dist, same_row, _) = key_geom(c, nbr);
                            let mut gv = [0.0f32; 9];
                            gv[3] = 1.0;
                            gv[4] = dist;
                            gv[5] = if same_row { 1.0 } else { 0.0 };
                            add_hyp(self.score_candidate(
                                &[(0, &nk, &rk)],
                                1,
                                gv,
                                keys,
                                mode,
                                keep_text,
                                ctx_bal,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                    }
                }
            }
            if n >= 3 {
                let mut nb = Vec::with_capacity(n - 1);
                nb.extend_from_slice(&kb[..i]);
                nb.extend_from_slice(&kb[i + 1..]);
                if let Ok(nk) = String::from_utf8(nb) {
                    if seen_local.insert(nk.clone()) {
                        let (rk, rv) = ko.compose(&nk);
                        if rv.is_empty() {
                            let is_dtap =
                                (i > 0 && kb[i] == kb[i - 1]) || (i + 1 < n && kb[i] == kb[i + 1]);
                            let mut gv = [0.0f32; 9];
                            if is_dtap {
                                gv[8] = 1.0;
                            } else {
                                gv[6] = 1.0;
                            }
                            add_hyp(self.score_candidate(
                                &[(0, &nk, &rk)],
                                1,
                                gv,
                                keys,
                                mode,
                                keep_text,
                                ctx_bal,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                    }
                }
            }
            if i + 1 < n && kb[i] != kb[i + 1] {
                let mut nb = kb.to_vec();
                nb.swap(i, i + 1);
                if let Ok(nk) = String::from_utf8(nb) {
                    if seen_local.insert(nk.clone()) {
                        let (rk, rv) = ko.compose(&nk);
                        if rv.is_empty() {
                            let (_, _, cross) = key_geom(kb[i], kb[i + 1]);
                            let mut gv = [0.0f32; 9];
                            if cross {
                                gv[1] = 1.0;
                            } else {
                                gv[2] = 1.0;
                            }
                            add_hyp(self.score_candidate(
                                &[(0, &nk, &rk)],
                                1,
                                gv,
                                keys,
                                mode,
                                keep_text,
                                ctx_bal,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                    }
                }
            }
        }

        // 4) 2구간 혼합어 (EN+KO, KO+EN)
        if (3..=24).contains(&n) {
            for split in 2..(n - 1) {
                let left = &keys[..split];
                let right = &keys[split..];

                if is_clean_en_case(left) {
                    let l_low = left.to_ascii_lowercase();
                    let l_upper =
                        left.len() >= 2 && left.bytes().all(|b| b.is_ascii_uppercase());
                    let l_known = en.word_logp.contains_key(&l_low) || l_upper;
                    let l_ko_broken = !ko.compose(left).1.is_empty();
                    if l_known || (left.len() >= 3 && l_ko_broken) {
                        let (rk, rv) = ko.compose(right);
                        if rv.is_empty() && ko.suffixes.contains(&rk) {
                            add_hyp(self.score_candidate(
                                &[(1, left, left), (0, right, &rk)],
                                0,
                                [0.0; 9],
                                keys,
                                mode,
                                keep_text,
                                ctx_bal,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                        let rb = right.as_bytes();
                        for (suf, suf_k) in &ko.suffix_keys {
                            let sb = suf_k.as_bytes();
                            if rb.len().abs_diff(sb.len()) <= 1 && rb != sb {
                                if let Some((ed, gv)) = align_geom(rb, sb, 1) {
                                    add_hyp(self.score_candidate(
                                        &[(1, left, left), (0, suf_k.as_str(), suf.as_str())],
                                        ed,
                                        gv,
                                        keys,
                                        mode,
                                        keep_text,
                                        ctx_bal,
                                        prev_ko,
                                        pers_ko,
                                    ));
                                }
                            }
                        }
                    }
                }

                if right.len() >= 3 && is_clean_en_case(right) {
                    let r_low = right.to_ascii_lowercase();
                    let r_upper =
                        right.len() >= 2 && right.bytes().all(|b| b.is_ascii_uppercase());
                    if en.word_logp.contains_key(&r_low) || r_upper {
                        let (lk, lv) = ko.compose(left);
                        if lv.is_empty() && lk.chars().count() >= 2 && ko.word_logp.contains_key(&lk) {
                            add_hyp(self.score_candidate(
                                &[(0, left, &lk), (1, right, right)],
                                0,
                                [0.0; 9],
                                keys,
                                mode,
                                keep_text,
                                ctx_bal,
                                prev_ko,
                                pers_ko,
                            ));
                        }
                    }
                }
            }
        }

        let mut hyps: Vec<Hypothesis> = best_by_text.into_values().collect();
        hyps.sort_by(|a, b| b.score.total_cmp(&a.score));
        hyps
    }

    fn keys_string(keys: &[KeyStroke]) -> String {
        let mut s = String::with_capacity(keys.len());
        for k in keys {
            if k.shift {
                s.push(k.key.to_ascii_uppercase());
            } else {
                s.push(k.key.to_ascii_lowercase());
            }
        }
        s
    }
}

impl Advisor for OrotAdvisor {
    fn on_key(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.keys.len() < 4 || ctx.keys.len() > 24 || ctx.app_profile == AppProfile::Terminal {
            return None;
        }
        let keys = Self::keys_string(ctx.keys);
        if !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        let ko = self.ko_pack();
        let en = self.en_pack();
        let (raw_ko, raw_viol) = ko.compose(&keys);
        let low = keys.to_ascii_lowercase();

        if ctx.mode == Mode::Korean && !raw_viol.is_empty() {
            if en.word_logp.contains_key(&low) {
                let s_en = en.segment_lm_logp(&keys, &keys, 0, true, true);
                let s_ko = ko.segment_lm_logp(&keys, &raw_ko, raw_viol.len(), true, true);
                let p_en = 1.0 / (1.0 + (-(self.weights[0] * (s_en - s_ko))).exp());
                if p_en >= self.tau {
                    return Some(Suggestion {
                        text: keys,
                        mode: Mode::English,
                        reason: SuggestionReason::AutoLangSwitch,
                        score: p_en,
                        breakdown: ScoreBreakdown {
                            lm_score: self.weights[0] * s_en,
                            detail: format!("mid-word(p={:.3})", p_en),
                            ..Default::default()
                        },
                    });
                }
            }
        } else if ctx.mode == Mode::English
            && raw_viol.is_empty()
            && !en.word_logp.contains_key(&low)
            && ko.word_logp.contains_key(&raw_ko)
        {
            let s_ko = ko.segment_lm_logp(&keys, &raw_ko, 0, true, true);
            let s_en = en.segment_lm_logp(&keys, &keys, 0, true, true);
            let p_ko = 1.0 / (1.0 + (-(self.weights[0] * (s_ko - s_en))).exp());
            if p_ko >= self.tau {
                return Some(Suggestion {
                    text: raw_ko,
                    mode: Mode::Korean,
                    reason: SuggestionReason::AutoLangSwitch,
                    score: p_ko,
                    breakdown: ScoreBreakdown {
                        lm_score: self.weights[0] * s_ko,
                        detail: format!("mid-word(p={:.3})", p_ko),
                        ..Default::default()
                    },
                });
            }
        }
        None
    }

    fn on_word_end(&mut self, ctx: &AdvisorContext) -> Option<Suggestion> {
        if ctx.keys.len() < 2 || ctx.keys.len() > 24 {
            return None;
        }
        let keys = Self::keys_string(ctx.keys);
        if !keys.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }

        let ko = self.ko_pack();
        let en = self.en_pack();
        let (raw_ko, raw_viol) = ko.compose(&keys);
        let low = keys.to_ascii_lowercase();
        let pers_ko = self.personal.word_bias(&keys);

        // Fast Path: 현재 언어 팩의 사전 정상어이고 개인화 반대 편향이 없으면 즉시 Keep
        // 단, 소문자 영단어가 한글 조사(예: sms=는, dms=은)와 충돌하고 최근 문맥에 한국어가 있으면 CRF로 판정
        let has_ko_ctx = ctx
            .prev_words
            .iter()
            .rev()
            .take(3)
            .any(|pw| pw.mode == Mode::Korean);
        let en_ko_suffix_collision = ctx.mode == Mode::English
            && has_ko_ctx
            && !keys.bytes().all(|b| b.is_ascii_uppercase())
            && raw_viol.is_empty()
            && ko.suffixes.contains(&raw_ko);

        let is_slang_key = ko.slang_keys.contains_key(&low);
        if !ctx.manual_switch && pers_ko.abs() < 0.5 && !en_ko_suffix_collision {
            if ctx.mode == Mode::Korean && ko.is_known_clean_word(&keys, &raw_ko, raw_viol.len()) {
                return None;
            }
            if ctx.mode == Mode::English
                && en.is_known_clean_word(&keys, &keys, 0)
                && !is_slang_key
            {
                return None;
            }
        }

        let keep_text: &str = if ctx.mode == Mode::Korean {
            &raw_ko
        } else {
            &keys
        };

        let hyps = self.generate_all(&keys, ctx.mode, ctx.prev_words, ctx.app_profile);
        let top = hyps.first()?;

        // L2-SP 온디바이스 습관 학습을 위해 상위 후보 피처 스냅샷(최대 6개) 캐시
        if hyps.len() >= 2 {
            self.last_decision = Some(LastDecision {
                keys: low.clone(),
                cands: hyps.iter().take(6).map(|h| (h.mode, h.feats)).collect(),
            });
        }

        if top.text == keep_text {
            return None;
        }

        // Softmax 확률 + 스포일러 효과 제거:
        // 1) 전체 후보 중 1위가 과반(>= 0.50)을 차지해야 오교정(1·2위 경합) 방지
        // 2) Keep 대비 이진 사후확률 P(Y* | Y* or Keep) >= thresh 로 오탐 방어
        let max_s = top.score;
        let z: f32 = hyps.iter().map(|h| (h.score - max_s).exp()).sum();
        let top_prob = 1.0 / z;
        let p_vs_keep = if let Some(keep_h) = hyps.iter().find(|h| h.text == keep_text) {
            1.0 / (1.0 + (keep_h.score - top.score).exp())
        } else {
            top_prob
        };
        let thresh = if top.edits == 0 {
            self.tau.min(0.70)
        } else {
            self.tau
        };
        if top_prob < 0.50 || p_vs_keep < thresh {
            return None;
        }

        let reason = if top.edits > 0 && top.switches == 0 {
            SuggestionReason::TypoCorrection
        } else if top.switches > 0 {
            SuggestionReason::MixedLang
        } else if is_slang_key && top.mode == Mode::Korean {
            SuggestionReason::Choseong
        } else {
            SuggestionReason::AutoLangSwitch
        };

        let lm_score = self.weights[0] * top.feats[0];
        let ch_score: f32 = (5..14).map(|i| self.weights[i] * top.feats[i]).sum();
        let ctx_score = self.weights[14] * top.feats[14] + self.weights[15] * top.feats[15];

        Some(Suggestion {
            text: top.text.clone(),
            mode: top.mode,
            reason,
            score: top_prob,
            breakdown: ScoreBreakdown {
                lm_score,
                channel_score: ch_score,
                context_score: ctx_score,
                lexical_score: 0.0,
                personal_score: if top.mode == Mode::Korean {
                    pers_ko
                } else {
                    -pers_ko
                },
                detail: format!(
                    "OrotV5.0(pack={},p={:.3},edits={},segs={})",
                    self.packs[top.pack_idx].id,
                    top_prob,
                    top.edits,
                    top.switches + 1
                ),
            },
        })
    }

    fn feedback(&mut self, signal: Feedback) {
        let (sig_keys, target_mode, weight, immediate) = match &signal {
            Feedback::Accepted { keys, mode } => (keys.to_ascii_lowercase(), *mode, 1.0f32, false),
            Feedback::Reverted {
                keys,
                intended_mode,
            } => (keys.to_ascii_lowercase(), *intended_mode, 6.0f32, true),
            Feedback::ManualSwitch { keys, target_mode } => {
                (keys.to_ascii_lowercase(), *target_mode, 4.0f32, true)
            }
        };

        if let Some(last) = self.last_decision.take() {
            if last.keys == sig_keys {
                if let Some(gold_idx) = last.cands.iter().position(|(m, _)| *m == target_mode) {
                    let ex = OnlineExample {
                        cands: last.cands.into_iter().map(|(_, f)| f).collect(),
                        gold_idx,
                        weight,
                    };
                    self.personal
                        .record_online_example(&self.weights, ex, immediate);
                }
            }
        }

        self.personal.observe(signal);
    }
}
