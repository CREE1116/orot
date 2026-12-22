//! `orot/2` 텍스트 모델 -> `orot/3` 바이너리(Frequency-Ordered Static mmap 테이블) 변환기.
//!
//! 사용:
//!   cargo run --release -p orot-ml --example pack_orot3 -- models/model_v6.orot models/model_v6.orot3

use orot_ml::V6Decoder;
use std::env;
use std::time::Instant;

fn main() {
    let args: Vec<String> = env::args().collect();
    let src = args.get(1).map(String::as_str).unwrap_or("models/model_v6.orot");
    let dst = args.get(2).map(String::as_str).unwrap_or("models/model_v6.orot3");

    let t0 = Instant::now();
    let dec = V6Decoder::load_from_path(src).expect("load orot/2");
    let t_load2 = t0.elapsed();

    let t1 = Instant::now();
    dec.save_orot3(dst).expect("save orot/3");
    let t_save = t1.elapsed();

    let t2 = Instant::now();
    let dec3 = V6Decoder::load_from_path(dst).expect("load orot/3");
    let t_load3 = t2.elapsed();

    let s2 = std::fs::metadata(src).unwrap().len() as f64 / (1024.0 * 1024.0);
    let s3 = std::fs::metadata(dst).unwrap().len() as f64 / (1024.0 * 1024.0);
    println!(
        "Packed {src} ({s2:.2} MB, load {:.1}ms) -> {dst} ({s3:.2} MB, save {:.1}ms, mmap load {:.2}ms) | label={}",
        t_load2.as_secs_f64() * 1000.0,
        t_save.as_secs_f64() * 1000.0,
        t_load3.as_secs_f64() * 1000.0,
        dec3.model_label(),
    );
}
