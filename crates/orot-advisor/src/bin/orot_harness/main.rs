//! Single self-contained pure-Rust binary harness for Orot (`orot-harness`, ZERO Python).
//!
//! Subcommands:
//!   build-ctx Build leakage-free pure-statistical OROTCTX1 context sidecar.
//!   train     Train Bayes-MBR weights natively in Rust from bench_v2/dev.json + splits/train.jsonl.
//!   calibrate Extract unpenalized posteriors in-memory, fit optimal T*, print NLL/Brier/ECE/Recall@K.
//!   pareto    Sweep MBR (alpha, alpha_typo, beta) in-memory; print Matched-FP Pareto frontier.
//!   gate      End-to-end OrotEngine evaluation with deduplicated exact binomial McNemar gate.
//!   hard      7-track ceiling-breaking stress suite (StackOverflow coding, code+KO, dev acronyms,
//!             suffix consistency/wobble, context+real-human typos, full-sentence bidir, clean web FP/10k).
//!   pack      Pack Bayes-MBR model + weights + MbrConfig + KO_CLASS + SLIP + OROTCTX1 into a single OROT3 binary.
//!   inspect   Inspect top candidates, 33-feature contributions, posteriors, and hold/MBR decisions for any input.
mod build_ctx;
mod data;
mod hard;
mod stats;
mod train;
mod typo_bench;

use data::{is_ok, load_bench_v1, load_bench_v2, Row};
use orot_advisor::{ContextLm, DecodeMode, MbrConfig, Model, ModelAdvisor};
use orot_core::{KeyEvent, KeyStroke, Mode, OrotEngine};
use orot_ml::hangul::keys_to_hangul;
use orot_ml::v6::{bayes, word, V6Decoder};
use orot_ml::Mode as MlMode;
use stats::{
    eval_calibration, fit_temperature, is_clean_track, is_interv_track, precompute_marginals, print_pareto,
    summarize_mcnemar, PostCase,
};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

#[derive(Clone)]
struct ModelSpec {
    label: String,
    decoder: String, // "noop" | "baseline" | "v6-mbr" | "bayes-mbr"
    model: PathBuf,
    bayes_weights: Option<PathBuf>,
    ctx_lm: Option<PathBuf>,
    cfg: MbrConfig,
}

fn parse_spec(s: &str) -> Result<ModelSpec, String> {
    let (label, rest) = s.split_once('=').ok_or_else(|| format!("bad spec (need label=...): {s}"))?;
    let (dec, rest) = rest.split_once(':').ok_or_else(|| format!("bad spec (need decoder:...): {s}"))?;
    let mut parts = rest.split(':');
    let model_str = parts.next().unwrap_or("");
    let mut cfg = MbrConfig::default();
    let mut bayes_weights = None;
    let mut ctx_lm = None;
    for kv in parts {
        if kv.is_empty() {
            continue;
        }
        let (k, v) = kv.split_once('=').ok_or_else(|| format!("bad option '{kv}' in spec"))?;
        match k {
            "bayes-weights" => bayes_weights = Some(PathBuf::from(v)),
            "ctx-lm" => ctx_lm = Some(PathBuf::from(v)),
            "temp" => cfg.temp = v.parse().map_err(|_| format!("bad temp: {v}"))?,
            "alpha" => cfg.alpha = v.parse().map_err(|_| format!("bad alpha: {v}"))?,
            "alpha-typo" => cfg.alpha_typo = v.parse().map_err(|_| format!("bad alpha-typo: {v}"))?,
            "alpha-typo-real" => cfg.alpha_typo_real = v.parse().map_err(|_| format!("bad alpha-typo-real: {v}"))?,
            "beta" => cfg.beta = v.parse().map_err(|_| format!("bad beta: {v}"))?,
            "beta-typo" => cfg.beta_typo = v.parse().map_err(|_| format!("bad beta-typo: {v}"))?,
            "hold-delta" => cfg.hold_delta = v.parse().map_err(|_| format!("bad hold-delta: {v}"))?,
            "hold-switch-delta" => cfg.hold_switch_delta = v.parse().map_err(|_| format!("bad hold-switch-delta: {v}"))?,
            "hold-typo-delta" => cfg.hold_typo_delta = v.parse().map_err(|_| format!("bad hold-typo-delta: {v}"))?,
            "ctx-lam0" => cfg.ctx_lambda0 = v.parse().map_err(|_| format!("bad ctx-lam0: {v}"))?,
            "oov-ko" => cfg.oov_ko = v.parse().map_err(|_| format!("bad oov-ko: {v}"))?,
            "oov-en" => cfg.oov_en = v.parse().map_err(|_| format!("bad oov-en: {v}"))?,
            other => return Err(format!("unknown spec key: {other}")),
        }
    }
    Ok(ModelSpec {
        label: label.to_string(),
        decoder: dec.to_string(),
        model: PathBuf::from(model_str),
        bayes_weights,
        ctx_lm,
        cfg,
    })
}

fn to_decode_mode(s: &str) -> DecodeMode {
    match s {
        "v6-mbr" => DecodeMode::V6Mbr,
        "bayes-mbr" => DecodeMode::BayesMbr,
        "pure-graph" => DecodeMode::PureGraph,
        _ => DecodeMode::Baseline,
    }
}

fn run_noop(rows: &[Row]) -> (Vec<String>, f64, f64) {
    let t0 = Instant::now();
    let mut words = 0usize;
    let preds: Vec<String> = rows
        .iter()
        .map(|r| {
            words += r.keys.split_whitespace().count().max(1);
            if r.mode == "EN" {
                return r.keys.clone();
            }
            let mut out = String::new();
            let mut buf = String::new();
            for c in r.keys.chars() {
                if c.is_ascii_alphabetic() {
                    buf.push(c);
                } else {
                    if !buf.is_empty() {
                        out.push_str(&keys_to_hangul(&buf).0);
                        buf.clear();
                    }
                    out.push(c);
                }
            }
            if !buf.is_empty() {
                out.push_str(&keys_to_hangul(&buf).0);
            }
            out
        })
        .collect();
    let us_per_w = t0.elapsed().as_secs_f64() * 1_000_000.0 / words.max(1) as f64;
    (preds, us_per_w, 0.0)
}

fn run_engine(spec: &ModelSpec, rows: &[Row]) -> (Vec<String>, f64, f64) {
    if spec.decoder == "noop" {
        return run_noop(rows);
    }
    let spaces = AtomicUsize::new(0);
    let held = AtomicUsize::new(0);
    let words = AtomicUsize::new(0);
    let n_threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let chunk_size = rows.len() / n_threads + 1;
    let barrier = std::sync::Barrier::new(rows.chunks(chunk_size).len());
    let infer_us = AtomicUsize::new(0);
    let mode = to_decode_mode(&spec.decoder);
    let shared_ctx: Option<std::sync::Arc<ContextLm>> = spec
        .ctx_lm
        .as_ref()
        .map(|p| std::sync::Arc::new(ContextLm::load_from_path(p).expect("load ctx-lm")));

    let preds: Vec<String> = std::thread::scope(|s| {
        let hs: Vec<_> = rows
            .chunks(chunk_size)
            .map(|ch| {
                let (spaces, held, words, barrier, infer_us) = (&spaces, &held, &words, &barrier, &infer_us);
                let shared_ctx = shared_ctx.clone();
                s.spawn(move || {
                    let mut model = Model::load_from_path(&spec.model).expect("load model");
                    model.set_learning(false);
                    if spec.decoder != "auto" {
                        model.set_mbr_config(spec.cfg);
                        if let Some(ref p) = spec.bayes_weights {
                            model.load_bayes_weights_file(p).expect("load bayes weights");
                        }
                        if shared_ctx.is_some() {
                            model.set_context_lm(shared_ctx);
                        }
                        model.set_decode_mode(mode);
                    }
                    let mut e = OrotEngine::with_advisor(ModelAdvisor::new(Some(model)));
                    barrier.wait();
                    let t0 = Instant::now();
                    let out: Vec<String> = ch
                        .iter()
                        .map(|r| {
                            e.set_mode(if r.mode == "EN" { Mode::English } else { Mode::Korean });
                            e.force_commit();
                            e.sync_context_before_cursor("");
                            let mut out = String::new();
                            let mut wc = 1usize;
                            for c in r.keys.chars().chain(['\n']) {
                                let res = e.handle_key(match c {
                                    ' ' => KeyEvent::Space,
                                    '\n' => KeyEvent::Enter,
                                    c if c.is_ascii_alphabetic() => {
                                        KeyEvent::Letter(KeyStroke::new(c.to_ascii_lowercase(), c.is_ascii_uppercase()))
                                    }
                                    c => KeyEvent::Punct(c),
                                });
                                if c == ' ' {
                                    wc += 1;
                                    spaces.fetch_add(1, Relaxed);
                                    held.fetch_add((res.consume_key && res.commit.is_none()) as usize, Relaxed);
                                }
                                out.push_str(&res.commit.unwrap_or_default());
                                if !res.consume_key && c != '\n' {
                                    out.push(c);
                                }
                            }
                            words.fetch_add(wc, Relaxed);
                            out
                        })
                        .collect();
                    let dt_us = t0.elapsed().as_micros() as usize;
                    infer_us.fetch_max(dt_us, Relaxed);
                    out
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let elapsed_us = infer_us.load(Relaxed) as f64;
    let w = words.load(Relaxed).max(1) as f64;
    let sp = spaces.load(Relaxed);
    let hl = held.load(Relaxed);
    let held_pct = if sp > 0 { 100.0 * hl as f64 / sp as f64 } else { 0.0 };
    (preds, elapsed_us / w, held_pct)
}

fn v6_is_typo(h: &word::Hyp) -> bool {
    h.feats[word::F::ED_LOST as usize] > 0.0
        || h.feats[word::F::ED_GAIN as usize] > 0.0
        || h.feats[word::F::ED_CROSS as usize] > 0.0
        || h.feats[word::F::ED_SAME as usize] > 0.0
        || h.feats[word::F::ED_DUP as usize] > 0.0
}

fn dump_posteriors_in_memory(spec: &ModelSpec, rows: &[Row]) -> Vec<PostCase> {
    let mut dec = V6Decoder::load_from_path(&spec.model).expect("load model");
    dec.set_learning(false);
    let mode = if spec.decoder == "auto" {
        dec.decode_mode
    } else {
        dec.set_mbr_config(spec.cfg);
        if let Some(ref p) = spec.bayes_weights {
            dec.load_bayes_weights_file(p).expect("load bayes weights");
        }
        if let Some(ref p) = spec.ctx_lm {
            dec.load_context_lm(p).expect("load ctx-lm");
        }
        let m = to_decode_mode(&spec.decoder);
        dec.set_decode_mode(m);
        m
    };

    let n_threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let chunk_size = rows.len() / n_threads + 1;
    let dec_ref = &dec;
    std::thread::scope(|s| {
        let hs: Vec<_> = rows
            .chunks(chunk_size)
            .map(|ch| {
                s.spawn(move || {
                    ch.iter()
                        .map(|r| {
                            let m = if r.mode == "EN" { MlMode::English } else { MlMode::Korean };
                            let ws: Vec<&str> = r.keys.split(' ').filter(|w| !w.is_empty()).collect();
                            let gold_words: Vec<String> = r
                                .gold
                                .split('\t')
                                .next()
                                .unwrap_or("")
                                .split_whitespace()
                                .map(String::from)
                                .collect();
                            if ws.is_empty() {
                                return PostCase { track: r.track.clone(), cat: r.cat.clone(), gold_words, scores: Vec::new(), paths: Vec::new() };
                            }
                            let (scores, paths) = match mode {
                                DecodeMode::BayesMbr | DecodeMode::PureGraph => {
                                    let hyps: Vec<Vec<bayes::BHyp>> = ws
                                        .iter()
                                        .map(|k| {
                                            let mut v = dec_ref.bayes_word_hyps(k, &dec_ref.bayes_weights);
                                            v.truncate(32);
                                            v
                                        })
                                        .collect();
                                    let ps = dec_ref.bayes_paths(&hyps, m, None, &dec_ref.bayes_weights, 24);
                                    let sc: Vec<f32> = ps.iter().map(|p| p.score).collect();
                                    let pc = (0..ws.len())
                                        .map(|wi| {
                                            ps.iter()
                                                .map(|p| {
                                                    hyps[wi]
                                                        .get(p.picks[wi])
                                                        .map_or_else(|| (ws[wi].to_string(), true, false), |h| (h.text.clone(), h.literal == Some(m), h.is_typo))
                                                })
                                                .collect()
                                        })
                                        .collect();
                                    (sc, pc)
                                }
                                DecodeMode::V6Mbr | DecodeMode::Baseline => {
                                    let hyps: Vec<Vec<word::Hyp>> = ws
                                        .iter()
                                        .map(|k| {
                                            let mut v = dec_ref.word_hyps_unpenalized(k, &dec_ref.word_weights);
                                            v.truncate(24);
                                            v
                                        })
                                        .collect();
                                    let ps = dec_ref.paths_unpenalized(&hyps, m, None, &dec_ref.word_weights, 16);
                                    let sc: Vec<f32> = ps.iter().map(|p| p.score).collect();
                                    let pc = (0..ws.len())
                                        .map(|wi| {
                                            ps.iter()
                                                .map(|p| {
                                                    hyps[wi]
                                                        .get(p.picks[wi])
                                                        .map_or_else(|| (ws[wi].to_string(), true, false), |h| (h.text.clone(), h.literal == Some(m), v6_is_typo(h)))
                                                })
                                                .collect()
                                        })
                                        .collect();
                                    (sc, pc)
                                }
                            };
                            PostCase { track: r.track.clone(), cat: r.cat.clone(), gold_words, scores, paths }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

struct GateSummary {
    tmean: f64,
    clean_fp: f64,
    ko_fp: f64,
    intv_rec: f64,
    tr_ok: BTreeMap<String, usize>,
    tr_tot: BTreeMap<String, usize>,
}

fn report_gate(label: &str, rows: &[Row], preds: &[String], us_per_w: f64, held_pct: f64) -> GateSummary {
    let mut tr_ok: BTreeMap<String, usize> = BTreeMap::new();
    let mut tr_tot: BTreeMap<String, usize> = BTreeMap::new();
    let (mut c_fp, mut c_tot, mut k_fp, mut k_tot, mut i_ok, mut i_tot) = (0, 0, 0, 0, 0, 0);
    for (r, p) in rows.iter().zip(preds) {
        let ok = is_ok(&r.gold, p);
        *tr_tot.entry(r.track.clone()).or_default() += 1;
        *tr_ok.entry(r.track.clone()).or_default() += ok as usize;
        if is_clean_track(&r.track) {
            c_tot += 1;
            c_fp += (!ok) as usize;
            if r.track == "guard" && r.cat == "ko_sent" {
                k_tot += 1;
                k_fp += (!ok) as usize;
            }
        } else if is_interv_track(&r.track) {
            i_tot += 1;
            i_ok += ok as usize;
        }
    }
    let tmean = if tr_tot.is_empty() {
        0.0
    } else {
        100.0 * tr_tot.iter().map(|(t, &tot)| *tr_ok.get(t).unwrap_or(&0) as f64 / tot as f64).sum::<f64>()
            / tr_tot.len() as f64
    };
    let clean_fp = 100.0 * c_fp as f64 / c_tot.max(1) as f64;
    let ko_fp = 100.0 * k_fp as f64 / k_tot.max(1) as f64;
    let intv_rec = 100.0 * i_ok as f64 / i_tot.max(1) as f64;
    println!(
        "[{label:<15}] TrackMean={tmean:6.2}% | CleanFP={clean_fp:5.2}% ({c_fp}/{c_tot}) | ko_sentFP={ko_fp:5.2}% ({k_fp}/{k_tot}) | IntvRec={intv_rec:6.2}% | {us_per_w:5.1}us/w | held={held_pct:4.2}%"
    );
    GateSummary { tmean, clean_fp, ko_fp, intv_rec, tr_ok, tr_tot }
}

fn append_log(root: &Path, split_tag: &str, spec: &ModelSpec, s: &GateSummary, us_per_w: f64, held_pct: f64, w: usize, l: usize, regs: usize) {
    let p = root.join("ml/results_orot_harness.tsv");
    let exists = p.exists();
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        if !exists {
            let _ = writeln!(f, "splits\tlabel\tdecoder\ttrack_mean\tclean_fp\tko_sent_fp\tintv_rec\tus_per_word\theld_pct\twins\tlosses\tregressions");
        }
        let _ = writeln!(
            f,
            "{split_tag}\t{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.2}\t{:.2}\t{w}\t{l}\t{regs}",
            spec.label, spec.decoder, s.tmean, s.clean_fp, s.ko_fp, s.intv_rec, us_per_w, held_pct
        );
    }
}

fn find_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().position(|x| x == flag).and_then(|i| args.get(i + 1).map(String::as_str))
}

fn find_multi_flag(args: &[String], flag: &str) -> Vec<String> {
    let Some(pos) = args.iter().position(|x| x == flag) else { return Vec::new() };
    args[pos + 1..].iter().take_while(|s| !s.starts_with("--")).cloned().collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");
    let root = find_flag(&args, "--root").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));

    match cmd {
        "pack" => {
            let model_path = PathBuf::from(find_flag(&args, "--model").expect("--model required"));
            let out_path = PathBuf::from(find_flag(&args, "--out").expect("--out required"));
            let version = find_flag(&args, "--version").unwrap_or("v25.0-bayes5");
            let t0 = Instant::now();
            let mut dec = V6Decoder::load_from_path(&model_path).expect("load source model");
            let t_src = t0.elapsed();
            dec.set_model_version(version);
            let mut cfg = MbrConfig::default();
            if let Some(v) = find_flag(&args, "--temp") { cfg.temp = v.parse().expect("temp"); }
            if let Some(v) = find_flag(&args, "--alpha") { cfg.alpha = v.parse().expect("alpha"); }
            if let Some(v) = find_flag(&args, "--alpha-typo") { cfg.alpha_typo = v.parse().expect("alpha-typo"); }
            if let Some(v) = find_flag(&args, "--alpha-typo-real") { cfg.alpha_typo_real = v.parse().expect("alpha-typo-real"); }
            if let Some(v) = find_flag(&args, "--beta") { cfg.beta = v.parse().expect("beta"); }
            if let Some(v) = find_flag(&args, "--beta-typo") { cfg.beta_typo = v.parse().expect("beta-typo"); }
            if let Some(v) = find_flag(&args, "--hold-delta") { cfg.hold_delta = v.parse().expect("hold-delta"); }
            if let Some(v) = find_flag(&args, "--hold-switch-delta") { cfg.hold_switch_delta = v.parse().expect("hold-switch-delta"); }
            if let Some(v) = find_flag(&args, "--hold-typo-delta") { cfg.hold_typo_delta = v.parse().expect("hold-typo-delta"); }
            if let Some(v) = find_flag(&args, "--ctx-lam0") { cfg.ctx_lambda0 = v.parse().expect("ctx-lam0"); }
            if let Some(v) = find_flag(&args, "--oov-ko") { cfg.oov_ko = v.parse().expect("oov-ko"); }
            if let Some(v) = find_flag(&args, "--oov-en") { cfg.oov_en = v.parse().expect("oov-en"); }
            dec.set_mbr_config(cfg);
            if let Some(w_path) = find_flag(&args, "--bayes-weights") {
                dec.load_bayes_weights_file(w_path).expect("load bayes-weights");
            }
            if let Some(c_path) = find_flag(&args, "--ctx-lm") {
                dec.load_context_lm(c_path).expect("load ctx-lm");
            }
            dec.set_decode_mode(DecodeMode::BayesMbr);

            let t1 = Instant::now();
            dec.save_orot3(&out_path).expect("save_orot3");
            let t_save = t1.elapsed();

            let t2 = Instant::now();
            let packed = V6Decoder::load_from_path(&out_path).expect("reload packed orot3");
            let t_mmap = t2.elapsed();

            let sz_mb = fs::metadata(&out_path).map_or(0.0, |m| m.len() as f64 / (1024.0 * 1024.0));
            println!(
                "Packed -> {} ({sz_mb:.2} MB) | label={} | src_load={:.0}ms save={:.0}ms mmap_load={:.2}ms | mode={:?} ctx={} class={} slip={}",
                out_path.display(),
                packed.model_label(),
                t_src.as_secs_f64() * 1000.0,
                t_save.as_secs_f64() * 1000.0,
                t_mmap.as_secs_f64() * 1000.0,
                packed.decode_mode,
                packed.has_context_lm(),
                packed.has_ko_class(),
                packed.has_slip_logp(),
            );
            // Parity check against source decoder
            let checks = [
                (MlMode::English, "dkssudgktpdy"),
                (MlMode::English, "wp zmrlfh"),
                (MlMode::Korean, "hello"),
                (MlMode::Korean, "prdmf"),
                (MlMode::Korean, "useStaterh"),
                (MlMode::Korean, "tkdydehlf eosms"),
                (MlMode::Korean, "whswogkrp ehsl"),
                (MlMode::Korean, "to GPU"),
                (MlMode::Korean, "an hour"),
            ];
            let mut mismatches = 0usize;
            for (m, k) in checks {
                let a = dec.read_bayes(k, m);
                let b = packed.read_bayes(k, m);
                if a != b {
                    eprintln!("  PARITY MISMATCH [{m:?}] {k:?}: src={a:?} vs packed={b:?}");
                    mismatches += 1;
                }
            }
            println!("Parity check: {}/{} exact matches", checks.len() - mismatches, checks.len());
            assert_eq!(mismatches, 0, "packed OROT3 parity check failed");
        }
        "inspect" => {
            let spec_str = find_flag(&args, "--model").expect("--model <spec> required");
            let spec = parse_spec(spec_str).expect("parse spec");
            let mode_s = find_flag(&args, "--mode").unwrap_or("KO");
            let m = if mode_s.eq_ignore_ascii_case("EN") { MlMode::English } else { MlMode::Korean };
            let keys_str = find_flag(&args, "--keys").expect("--keys required");
            let prev_str = find_flag(&args, "--prev").unwrap_or("");
            let top_k: usize = find_flag(&args, "--top").and_then(|v| v.parse().ok()).unwrap_or(6);

            let mut dec = V6Decoder::load_from_path(&spec.model).expect("load model");
            dec.set_learning(false);
            if spec.decoder != "auto" {
                dec.set_mbr_config(spec.cfg);
                if let Some(ref p) = spec.bayes_weights {
                    dec.load_bayes_weights_file(p).expect("load bayes weights");
                }
                if let Some(ref p) = spec.ctx_lm {
                    dec.load_context_lm(p).expect("load ctx-lm");
                }
                dec.set_decode_mode(to_decode_mode(&spec.decoder));
            }
            let prev_words: Vec<orot_ml::PrevWord> = prev_str
                .split_whitespace()
                .map(|w| orot_ml::PrevWord {
                    text: w.to_string(),
                    mode: if w.chars().any(data::is_hangul) { MlMode::Korean } else { MlMode::English },
                })
                .collect();
            let ws: Vec<&str> = keys_str.split_whitespace().collect();
            let ctx = orot_ml::AdvisorContext {
                keys: &[],
                mode: m,
                manual_switch: false,
                prev_words: &prev_words,
                app_profile: orot_ml::AppProfile::Normal,
            };
            let amb = dec.is_ambiguous(&ws, &ctx);
            let out = dec.decide(&ws, &ctx);
            let hyps: Vec<Vec<bayes::BHyp>> = ws
                .iter()
                .map(|k| {
                    let mut v = dec.bayes_word_hyps(k, &dec.bayes_weights);
                    v.truncate(32);
                    v
                })
                .collect();
            let p_len = prev_words.len();
            let p1 = prev_words.last();
            let p2 = if p_len >= 2 { prev_words.get(p_len - 2) } else { None };
            let paths = dec.bayes_paths_ctx(&hyps, m, p1, p2, &dec.bayes_weights, 24);
            let inv_t = 1.0 / dec.mbr.temp.max(1e-3);
            let max_s = paths.iter().map(|p| p.score).fold(f32::NEG_INFINITY, f32::max);
            let z: f32 = paths.iter().map(|p| ((p.score - max_s) * inv_t).exp()).sum();
            println!("=== Inspect: {} ({:?}) | mode={m:?} prev={prev_str:?} keys={keys_str:?} ===", dec.model_label(), dec.decode_mode);
            println!(
                "Decision: {:?} | is_ambiguous={amb} | T={:.3} a={:.2} at={:.2} atr={:.2} b={:.2} bt={:.2} h_sw={:.2} h_ty={:.2}",
                out.iter().map(|o| o.as_ref().map(|s| s.text.as_str())).collect::<Vec<_>>(),
                dec.mbr.temp, dec.mbr.alpha, dec.mbr.alpha_typo, dec.mbr.alpha_typo_real,
                dec.mbr.beta, dec.mbr.beta_typo, dec.mbr.hold_switch_delta, dec.mbr.hold_typo_delta
            );
            for (rank, p) in paths.iter().take(top_k).enumerate() {
                let text: String = p.picks.iter().zip(&hyps).map(|(&i, hs)| hs[i].text.as_str()).collect::<Vec<_>>().join(" ");
                let prob = ((p.score - max_s) * inv_t).exp() / z.max(1e-12);
                let is_lit = p.picks.iter().zip(&hyps).all(|(&i, hs)| hs[i].literal == Some(m));
                let is_typo = p.picks.iter().zip(&hyps).any(|(&i, hs)| hs[i].is_typo);
                let mut contribs: Vec<(&str, f32)> = bayes::BFEATURE_NAMES
                    .iter()
                    .enumerate()
                    .filter_map(|(j, &nm)| {
                        let c = p.feats[j] * dec.bayes_weights[j];
                        (c.abs() > 0.02).then_some((nm, c))
                    })
                    .collect();
                contribs.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
                let top_c: Vec<String> = contribs.iter().take(8).map(|(nm, c)| format!("{nm}:{c:+.2}")).collect();
                println!(
                    "  #{:<2} {:<20} score={:7.2} prob={:5.1}% lit={:<5} typo={:<5} | {}",
                    rank + 1, text, p.score, 100.0 * prob, is_lit, is_typo, top_c.join(" ")
                );
            }
        }
        "build-ctx" => {
            let out = PathBuf::from(find_flag(&args, "--out").unwrap_or("ml/ctx_v4.octx"));
            build_ctx::run_build_ctx(&root, &out).expect("build-ctx failed");
        }
        "build-key-matrix" => {
            let out = PathBuf::from(find_flag(&args, "--out").unwrap_or("ml/key_matrix.kcm"));
            train::run_build_key_matrix(&root.join("ml/data/splits/train.jsonl"), &out)
                .expect("build-key-matrix failed");
        }
        "pure-bench" => {
            let model = PathBuf::from(find_flag(&args, "--model").unwrap_or("models/model.orot"));
            train::run_pure_bench(&root, &model).expect("pure-bench failed");
        }
        "build-graph-packs" => {
            let src = PathBuf::from(find_flag(&args, "--in").unwrap_or("models/model.orot"));
            let curated = PathBuf::from(find_flag(&args, "--curated").unwrap_or("ml/data/curated"));
            let out_dir = PathBuf::from(find_flag(&args, "--out-dir").unwrap_or("models/packs_graph"));
            train::run_build_graph_packs(&root, &src, &curated, &out_dir).expect("build-graph-packs failed");
        }
        "ds-bench" => {
            let model = PathBuf::from(find_flag(&args, "--model").unwrap_or("models/model.orot"));
            train::run_ds_bench(&root, &model).expect("ds-bench failed");
        }
        "bidir-bench" => {
            let model = PathBuf::from(find_flag(&args, "--model").unwrap_or("models/model.orot"));
            train::run_bidir_bench(&root, &model).expect("bidir-bench failed");
        }
        "prune-bench" => {
            let model = PathBuf::from(find_flag(&args, "--model").unwrap_or("models/model.orot"));
            train::run_prune_bench(&root, &model).expect("prune-bench failed");
        }
        "graph-bench" => {
            let model = PathBuf::from(find_flag(&args, "--model").unwrap_or("models/model.orot"));
            train::run_graph_bench(&root, &model).expect("graph-bench failed");
        }
        "rebuild-curated" => {
            let base = PathBuf::from(find_flag(&args, "--base").unwrap_or("models/model.orot"));
            let curated = PathBuf::from(find_flag(&args, "--curated").unwrap_or("ml/data/curated"));
            let out = PathBuf::from(find_flag(&args, "--out").unwrap_or("models/model_curated.orot"));
            let pack_dir = find_flag(&args, "--pack-dir").map(PathBuf::from);
            train::run_rebuild_curated(&base, &curated, &out, pack_dir.as_deref())
                .expect("rebuild-curated failed");
        }
        "train" => {
            let model = PathBuf::from(find_flag(&args, "--model").unwrap_or("models/model_v18.orot"));
            let ctx_lm = find_flag(&args, "--ctx-lm").map(PathBuf::from);
            let out = PathBuf::from(find_flag(&args, "--out").unwrap_or("ml/bayes_weights.tsv"));
            let mut cfg = MbrConfig::default();
            if let Some(v) = find_flag(&args, "--ctx-lam0") { cfg.ctx_lambda0 = v.parse().expect("ctx-lam0"); }
            if let Some(v) = find_flag(&args, "--oov-ko") { cfg.oov_ko = v.parse().expect("oov-ko"); }
            if let Some(v) = find_flag(&args, "--oov-en") { cfg.oov_en = v.parse().expect("oov-en"); }
            let rare: f64 = find_flag(&args, "--rare").and_then(|v| v.parse().ok()).unwrap_or(0.25);
            let l2: f64 = find_flag(&args, "--l2").and_then(|v| v.parse().ok()).unwrap_or(1e-5);
            let stage2_ctx = args.iter().any(|x| x == "--stage2-ctx");
            train::run_train(&model, ctx_lm.as_deref(), &root.join("ml/data/bench_v2"), &root.join("ml/data/splits/train.jsonl"), &out, cfg, rare, l2, stage2_ctx)
                .expect("train failed");
        }
        "calibrate" | "pareto" => {
            let splits: Vec<String> = find_flag(&args, "--splits").unwrap_or("dev,x1,x2").split(',').map(String::from).collect();
            let rows = load_bench_v2(&root.join("ml/data/bench_v2"), &splits).expect("load bench_v2");
            let spec_strs = find_multi_flag(&args, "--models");
            let targets: Vec<f64> = find_flag(&args, "--fp-targets")
                .unwrap_or("0.15,0.20,0.25,0.28,0.35,0.50,0.80,1.00")
                .split(',')
                .filter_map(|s| s.parse().ok())
                .collect();
            for s in spec_strs {
                let spec = parse_spec(&s).expect("parse spec");
                let t0 = Instant::now();
                let cases = dump_posteriors_in_memory(&spec, &rows);
                let dt = t0.elapsed().as_secs_f64();
                let all_c = eval_calibration(&cases, 1.0, false);
                let c1 = eval_calibration(&cases, 1.0, true);
                let t_opt = fit_temperature(&cases);
                let co = eval_calibration(&cases, t_opt, true);
                println!("\n=== Calibrate: {} (splits={splits:?}, N={}, {dt:.1}s) ===", spec.label, cases.len());
                println!("  Recall@K = {:6.3}%", 100.0 * all_c.recall_at_k);
                println!("  T=1.000  NLL={:.4}  Brier={:.4}  Top1={:6.2}%  ECE={:5.2}%", c1.nll, c1.brier, 100.0 * c1.top1, 100.0 * c1.ece);
                println!("  T={t_opt:.3}* NLL={:.4}  Brier={:.4}  Top1={:6.2}%  ECE={:5.2}%", co.nll, co.brier, 100.0 * co.top1, 100.0 * co.ece);
                for (mc, mh, cnt) in &co.bins {
                    println!("    {:5.1}% -> {:5.1}%  ({cnt})", 100.0 * mc, 100.0 * mh);
                }
                if cmd == "pareto" {
                    let temp = if (spec.cfg.temp - 1.0).abs() > 1e-4 { spec.cfg.temp as f64 } else { t_opt };
                    let pre = precompute_marginals(&cases, temp);
                    print_pareto(&spec.label, temp, &pre, &targets);
                }
            }
        }
        "gate" => {
            let bench_v1 = args.iter().any(|x| x == "--bench-v1");
            let show_tracks = args.iter().any(|x| x == "--tracks");
            let show_diffs: usize = find_flag(&args, "--show-diffs").and_then(|v| v.parse().ok()).unwrap_or(0);
            let log = args.iter().any(|x| x == "--log");
            let (split_tag, rows) = if bench_v1 {
                ("bench_v1".to_string(), load_bench_v1(&root.join("ml/data/bench_v1")).expect("load bench_v1"))
            } else {
                let s = find_flag(&args, "--splits").unwrap_or("dev,x1,x2");
                let splits: Vec<String> = s.split(',').map(String::from).collect();
                (s.to_string(), load_bench_v2(&root.join("ml/data/bench_v2"), &splits).expect("load bench_v2"))
            };
            let base_spec = parse_spec(find_flag(&args, "--baseline").expect("--baseline required")).expect("base spec");
            let cand_specs: Vec<ModelSpec> = find_multi_flag(&args, "--candidates").into_iter().map(|s| parse_spec(&s).expect("cand spec")).collect();
            println!("=== Engine Gate: {split_tag} (N={}) ===", rows.len());
            let (b_preds, b_us, b_held) = run_engine(&base_spec, &rows);
            let b_sum = report_gate(&base_spec.label, &rows, &b_preds, b_us, b_held);
            if args.iter().any(|x| x == "--dump-misses") {
                let mut by_cat: BTreeMap<(String, String), (usize, usize, Vec<(String, String, String, String)>)> = BTreeMap::new();
                for (r, p) in rows.iter().zip(&b_preds) {
                    let e = by_cat.entry((r.track.clone(), r.cat.clone())).or_insert((0, 0, Vec::new()));
                    e.0 += 1;
                    if !is_ok(&r.gold, p) {
                        e.1 += 1;
                        if e.2.len() < 4 {
                            e.2.push((r.mode.clone(), r.keys.clone(), p.clone(), r.gold.clone()));
                        }
                    }
                }
                let mut ranked: Vec<_> = by_cat.into_iter().filter(|(_, (_, m, _))| *m > 0).collect();
                ranked.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
                let tot_miss: usize = ranked.iter().map(|(_, (_, m, _))| *m).sum();
                println!("\n=== Error Breakdown: {} total misses / {} ({:.2}%) ===", tot_miss, rows.len(), 100.0 * tot_miss as f64 / rows.len() as f64);
                for ((tr, cat), (tot, miss, exs)) in ranked {
                    println!("  [{tr:<7}/{cat:<18}] miss={miss:4}/{tot:4} ({:5.1}%) | share={:4.1}%", 100.0 * miss as f64 / tot as f64, 100.0 * miss as f64 / tot_miss.max(1) as f64);
                    for (m, k, p, g) in exs {
                        println!("      ({m}) keys={k:?} -> pred={p:?} | gold={g:?}");
                    }
                }
            }
            if log {
                append_log(&root, &split_tag, &base_spec, &b_sum, b_us, b_held, 0, 0, 0);
            }
            for cs in &cand_specs {
                let (c_preds, c_us, c_held) = run_engine(cs, &rows);
                let c_sum = report_gate(&cs.label, &rows, &c_preds, c_us, c_held);
                let (w, l, _g, regs) = summarize_mcnemar(&rows, &b_preds, &c_preds, &base_spec.label, show_diffs);
                if show_tracks {
                    println!("  Per-track:");
                    for (t, &tot) in &b_sum.tr_tot {
                        let ba = 100.0 * *b_sum.tr_ok.get(t).unwrap_or(&0) as f64 / tot as f64;
                        let ca = 100.0 * *c_sum.tr_ok.get(t).unwrap_or(&0) as f64 / tot as f64;
                        println!("    {t:<12}: {ba:6.2}% -> {ca:6.2}% ({:+5.2})", ca - ba);
                    }
                }
                if log {
                    append_log(&root, &split_tag, cs, &c_sum, c_us, c_held, w, l, regs);
                }
            }
        }
        "hard" => {
            let web_splits: Vec<String> = find_flag(&args, "--web-splits").unwrap_or("x1,x2").split(',').map(String::from).collect();
            let bench_splits: Vec<String> = find_flag(&args, "--bench-splits").unwrap_or("x1,x2").split(',').map(String::from).collect();
            let human_split = find_flag(&args, "--human-split").unwrap_or("dev");
            let suite = hard::build_suite(&root, &web_splits, &bench_splits, human_split);
            let specs: Vec<ModelSpec> = find_multi_flag(&args, "--models").into_iter().map(|s| parse_spec(&s).expect("spec")).collect();
            for spec in &specs {
                hard::print_hard_report(&spec.label, &suite, |rows| {
                    let (preds, us, held) = run_engine(spec, rows);
                    (preds, us, held)
                });
            }
        }
        "split-packs" => {
            let src = find_flag(&args, "--in").expect("--in <model.orot> required");
            let out_dir = find_flag(&args, "--out-dir").expect("--out-dir <dir> required");
            let merge_tsv = find_flag(&args, "--merge-ko-vocab");
            let out_orot = find_flag(&args, "--out-orot");
            let weights_tsv = find_flag(&args, "--weights");
            let kcm_path = find_flag(&args, "--key-matrix");
            let en_kcm_path = find_flag(&args, "--en-key-matrix");
            let strip_ko = args.iter().any(|x| x == "--strip-ko-special");
            let t0 = Instant::now();
            let mut dec = V6Decoder::load_from_path(src).expect("load source model");
            if strip_ko {
                dec.strip_ko_special();
                println!("Stripped KO-only tables (SYLL, KO_CLASS, CTX_LM)");
            }
            if let Some(tsv) = merge_tsv {
                let n = dec.merge_ko_vocab_tsv(tsv).expect("merge ko vocab tsv");
                println!("Merged {} entries from {} into ko_vocab", n, tsv);
            }
            if let Some(kp) = kcm_path {
                let raw = fs::read(kp).expect("read key-matrix");
                let mat = orot_ml::key_channel::KeyChannelMatrix::from_bytes(&raw).expect("parse key-matrix");
                dec.set_ko_key_matrix(mat);
                println!("Loaded KO 47x47 KeyChannelMatrix ({} bytes) from {}", raw.len(), kp);
            }
            if let Some(ekp) = en_kcm_path {
                let raw = fs::read(ekp).expect("read en-key-matrix");
                let mat = orot_ml::key_channel::KeyChannelMatrix::from_bytes(&raw).expect("parse en-key-matrix");
                dec.set_en_key_matrix(mat);
                println!("Loaded EN 47x47 KeyChannelMatrix ({} bytes) from {}", raw.len(), ekp);
            }
            if let Some(wp) = weights_tsv {
                dec.load_bayes_weights_file(wp).expect("load bayes-weights");
                println!("Loaded weights from {}", wp);
            }
            if let Some(op) = out_orot {
                dec.save_orot3(op).expect("save orot3");
                println!("Saved updated orot3 to {}", op);
            }
            let (ko_p, en_p) = dec.save_opacks(out_dir).expect("save opacks");
            let ko_mb = fs::metadata(&ko_p).map(|m| m.len() as f64 / 1048576.0).unwrap_or(0.0);
            let en_mb = fs::metadata(&en_p).map(|m| m.len() as f64 / 1048576.0).unwrap_or(0.0);
            let t1 = Instant::now();
            let reloaded = V6Decoder::from_pack_dir(out_dir).expect("reload opacks");
            let load_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let packs: Vec<&str> = reloaded.active_packs().iter().map(|p| p.lang_id.as_str()).collect();
            println!(
                "Split {} -> {} ({:.2} MB) + {} ({:.2} MB) in {:.2}s | mmap reload: {:.2} ms | packs={:?} | label={}",
                src,
                ko_p.display(),
                ko_mb,
                en_p.display(),
                en_mb,
                t0.elapsed().as_secs_f64(),
                load_ms,
                packs,
                reloaded.model_label()
            );
        }
        "build-ja-pack" => {
            let mozc_dir = find_flag(&args, "--mozc-dir").expect("--mozc-dir <ml/data/ja/mozc> required");
            let out = find_flag(&args, "--out").unwrap_or("models/packs/ja.opack");
            let ver = find_flag(&args, "--version").unwrap_or("2.0-mozc");
            let t0 = Instant::now();
            let (entries, bytes) =
                orot_ml::JaPack::build_from_mozc(Path::new(mozc_dir), Path::new(out), ver)
                    .expect("build ja.opack v2");
            let t1 = Instant::now();
            let pack = orot_ml::OpackFile::map_file(out).expect("map ja.opack");
            let ja = orot_ml::JaPack::from_opack(&pack).expect("load JaPack");
            let load_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let (s1, c1, _) = ja.viterbi_convert("きょうはいいてんきですね");
            let (s2, c2, _) = ja.viterbi_convert("にほんごをべんきょうしています");
            println!(
                "Built {} ({:.2} MB, {} readings) in {:.2}s | mmap reload: {:.2} ms | きょう={:?} | Viterbi: {} ({:.0}) / {} ({:.0})",
                out,
                bytes as f64 / 1048576.0,
                entries,
                t0.elapsed().as_secs_f64(),
                load_ms,
                ja.kanji_candidates("きょう").into_iter().take(4).collect::<Vec<_>>(),
                s1,
                c1,
                s2,
                c2
            );
        }
        "build-zh-pack" => {
            let zh_dir = find_flag(&args, "--zh-dir").expect("--zh-dir <ml/data/zh> required");
            let out = find_flag(&args, "--out").unwrap_or("models/packs/zh.opack");
            let ver = find_flag(&args, "--version").unwrap_or("1.0-rime");
            let t0 = Instant::now();
            let (entries, bytes) =
                orot_ml::ZhPack::build_from_rime_ice(Path::new(zh_dir), Path::new(out), ver)
                    .expect("build zh.opack");
            let t1 = Instant::now();
            let pack = orot_ml::OpackFile::map_file(out).expect("map zh.opack");
            let zh = orot_ml::ZhPack::from_opack(&pack).expect("load ZhPack");
            let load_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let s1 = zh.suggest_pinyin("woxihuanchizhongguocai");
            let s2 = zh.suggest_pinyin("jintiantianqihenhao");
            println!(
                "Built {} ({:.2} MB, {} pinyin keys) in {:.2}s | mmap reload: {:.2} ms | Viterbi: {:?} / {:?}",
                out,
                bytes as f64 / 1048576.0,
                entries,
                t0.elapsed().as_secs_f64(),
                load_ms,
                s1,
                s2
            );
        }
        "typo-bench" => {
            let base = PathBuf::from(find_flag(&args, "--baseline").unwrap_or("models/model.orot"));
            let cand = PathBuf::from(find_flag(&args, "--candidate").unwrap_or("models/packs"));
            let splits = find_flag(&args, "--splits").unwrap_or("x3,x4,x5");
            typo_bench::run_typo_bench(&root, &base, &cand, splits);
        }
        _ => {
            eprintln!("Usage: orot-harness <build-ctx|train|calibrate|pareto|gate|hard|typo-bench|pack|split-packs|build-ja-pack|build-zh-pack|inspect> [flags]");
            let _ = fs::metadata(&root);
        }
    }
}
