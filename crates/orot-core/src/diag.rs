use crate::key::{AppProfile, Mode};
use std::collections::VecDeque;
use std::fmt::Write;

const MAX_DIAG_ENTRIES: usize = 256;

/// 일렉트론/디스코드 깨짐 진단을 위한 경량 이벤트 기록 (개인정보 보호를 위해 원문 텍스트는 남기지 않음)
#[derive(Debug, Clone)]
pub struct DiagEntry {
    pub seq: u64,
    pub event: &'static str,
    pub mode: Mode,
    pub app: AppProfile,
    pub preedit_chars: usize,
    pub commit_chars: usize,
    pub consumed: bool,
}

#[derive(Debug)]
pub struct DiagRing {
    next_seq: u64,
    entries: VecDeque<DiagEntry>,
}

impl Default for DiagRing {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagRing {
    pub fn new() -> Self {
        Self {
            next_seq: 1,
            entries: VecDeque::with_capacity(MAX_DIAG_ENTRIES),
        }
    }

    pub fn push(
        &mut self,
        event: &'static str,
        mode: Mode,
        app: AppProfile,
        preedit_chars: usize,
        commit_chars: usize,
        consumed: bool,
    ) {
        if self.entries.len() == MAX_DIAG_ENTRIES {
            self.entries.pop_front();
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.entries.push_back(DiagEntry {
            seq,
            event,
            mode,
            app,
            preedit_chars,
            commit_chars,
            consumed,
        });
    }

    pub fn dump(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "seq\tevent\tmode\tapp\tpreedit\tcommit\tconsumed");
        for e in &self.entries {
            let mode = match e.mode {
                Mode::Korean => "KO",
                Mode::English => "EN",
            };
            let app = match e.app {
                AppProfile::Normal => "normal",
                AppProfile::Electron => "electron",
                AppProfile::Terminal => "terminal",
            };
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                e.seq, e.event, mode, app, e.preedit_chars, e.commit_chars, e.consumed
            );
        }
        out
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
