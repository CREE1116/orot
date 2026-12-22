// 후보별 특징 기여도: why MODEL K|E 키...
use orot_ml::v6::{word::FEATURE_NAMES, V6Decoder};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let d = V6Decoder::load_from_path(&a[0]).unwrap();
    for keys in &a[1..] {
        println!("- {keys}");
        for h in d.word_hyps(keys, &d.word_weights).iter().take(3) {
            let f: Vec<String> = FEATURE_NAMES.iter().zip(h.feats).zip(d.word_weights).filter(|((_, x), _)| *x != 0.0)
                .map(|((n, x), w)| format!("{n}:{x:.1}*{w:.2}={:.1}", x * w)).collect();
            println!("  {:.2} {} | {}", h.score, h.text, f.join(" "));
        }
    }
}
