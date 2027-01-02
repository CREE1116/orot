//! `orot-daemon`: 로그인 세션당 1개만 실행되는 모델 데몬.
//!
//! 모델을 프로세스 1개에만 올리고, 앱에 로드된 `orot_tsf.dll`이 단어 끝에서 묻는 조언에 답한다.
//! 조합 상태는 들고 있지 않으므로 언제 죽거나 재시작해도 입력에 영향이 없다.
//! (macOS/Linux에서는 stdin/stdout 테스트 모드로 바로 프로토콜 검증 가능.)

// 로그인할 때 자동 실행되므로 콘솔 창이 뜨면 안 된다
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod settings_window;
#[cfg(windows)]
mod toast;
#[cfg(any(windows, test))]
mod update;

#[cfg(not(windows))]
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use orot_advisor::{Model, ModelAdvisor};
use orot_core::{Advisor, AdvisorContext, Feedback, Mode, Suggestion, SuggestionReason};
use orot_tsf::protocol::{decode_request, encode_response, Opts, Request, Response, ToggleKey};

/// 사용자 설정 (`%APPDATA%\Orot\config.ini`). 설정 창, 트레이, 단축키가 함께 바꾼다.
#[derive(Debug, Clone, Default, PartialEq)]
struct Config {
    opts: Opts,
    /// 영문 자동 전환 예외 앱 (소문자 실행 파일 이름)
    excluded: Vec<String>,
}

impl Config {
    /// 모르는 줄은 건너뛰고, 없는 값은 기본값을 쓴다.
    fn parse(ini: &str) -> Self {
        let mut c = Self::default();
        for (k, v) in ini.lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim();
            let on = v == "1" || v.eq_ignore_ascii_case("true");
            match k.trim() {
                "manual_mode" => c.opts.manual_mode = on,
                "auto_switch" => c.opts.auto_switch = on,
                "typo_fix" => c.opts.typo_fix = on,
                "sebeolsik" => {
                    c.opts.ko_layout = match v {
                        "2" | "390" => 2,
                        "1" | "true" | "TRUE" => 1,
                        _ => 0,
                    };
                }
                "en_layout" => {
                    c.opts.en_layout = match v {
                        "1" | "colemak" => 1,
                        "2" | "dvorak" => 2,
                        _ => 0,
                    };
                }
                "languages" => {
                    let mut ko = false;
                    let mut en = false;
                    let mut ja = false;
                    let mut zh = false;
                    for tok in v.split(['|', ',']).map(str::trim) {
                        match tok {
                            "ko" => ko = true,
                            "en" => en = true,
                            "ja" => ja = true,
                            "zh" => zh = true,
                            _ => {}
                        }
                    }
                    c.opts.only = match (ko, en) {
                        (true, false) => Some(Mode::Korean),
                        (false, true) => Some(Mode::English),
                        _ => None,
                    };
                    c.opts.ja_enabled = ja;
                    c.opts.zh_enabled = zh;
                }
                "learn_words" => c.opts.learn_words = on,
                "esc_to_english" => c.opts.esc_to_english = on,
                "caps_double" => c.opts.caps_double = on,
                "toggle_key" => {
                    c.opts.toggle_key = match v {
                        "ctrl" => ToggleKey::Ctrl,
                        "off" => ToggleKey::Off,
                        _ => ToggleKey::DoubleTap,
                    }
                }
                "double_tap_ms" => {
                    if let Ok(ms) = v.parse::<u16>() {
                        c.opts.double_tap_ms = ms.clamp(150, 600);
                    }
                }
                "excluded" => c.excluded = v.split('|').filter_map(exe_name).collect(),
                _ => {}
            }
        }
        c
    }

    fn to_ini(&self) -> String {
        let o = &self.opts;
        let mut langs = Vec::with_capacity(4);
        if o.only != Some(Mode::English) {
            langs.push("ko");
        }
        if o.only != Some(Mode::Korean) {
            langs.push("en");
        }
        if o.ja_enabled {
            langs.push("ja");
        }
        if o.zh_enabled {
            langs.push("zh");
        }
        format!(
            "manual_mode={}\nauto_switch={}\ntypo_fix={}\nlearn_words={}\nlanguages={}\nsebeolsik={}\nen_layout={}\nesc_to_english={}\ncaps_double={}\ntoggle_key={}\ndouble_tap_ms={}\nexcluded={}\n",
            u8::from(o.manual_mode),
            u8::from(o.auto_switch),
            u8::from(o.typo_fix),
            u8::from(o.learn_words),
            langs.join("|"),
            o.ko_layout,
            o.en_layout,
            u8::from(o.esc_to_english),
            u8::from(o.caps_double),
            match o.toggle_key {
                ToggleKey::DoubleTap => "double_tap",
                ToggleKey::Ctrl => "ctrl",
                ToggleKey::Off => "off",
            },
            o.double_tap_ms,
            self.excluded.join("|"),
        )
    }
}

/// 경로나 이름에서 비교용 실행 파일 이름을 뽑는다. `C:\x\Code.exe`, `code` -> `code.exe`
fn exe_name(input: &str) -> Option<String> {
    let name = input.trim().trim_matches('"').rsplit(['\\', '/']).next()?.trim().to_lowercase();
    if name.is_empty() || name.contains(['|', '\n', '\r']) {
        return None;
    }
    Some(if name.ends_with(".exe") { name } else { name + ".exe" })
}

/// 목록에서 상용구를 배운 단어와 가르는 표시
const SNIPPET_MARK: &str = "→ ";

/// `WORD\t낱말\t횟수`는 `낱말\t몇 회`으로, `키\t한글\t영문` 횟수는 `키\t무엇을 유지하는지`로 바꾼다.
fn learned_row(line: &str) -> Option<String> {
    if let Some((key, text)) = line.strip_prefix("SNIP\t").and_then(|l| l.split_once('\t')) {
        return Some(format!("{key}\t{SNIPPET_MARK}{text}"));
    }
    if let Some((word, n)) = line.strip_prefix("WORD\t").and_then(|l| l.split_once('\t')) {
        return Some(format!("{word}\t{n}회"));
    }
    let mut parts = line.split('\t');
    let key = parts.next()?;
    let ko = parts.next()?.parse::<f64>().ok()? > 0.0;
    let en = parts.next()?.parse::<f64>().ok()? > 0.0;
    let keeps = match (ko, en) {
        (true, true) => "변환 제외",
        (true, false) => "한글 유지",
        _ => "영문 유지",
    };
    Some(format!("{key}\t{keeps}"))
}

struct Daemon {
    advisor: Mutex<ModelAdvisor>,
    personal_path: Option<PathBuf>,
    /// 마지막으로 저장한 때. 저장하는 동안 잠가 두어 옛 내용이 새 내용을 덮지 않게 한다
    saved_at: Mutex<Option<Instant>>,
    /// 답을 보낸 뒤에 저장할 것이 있는가
    save_due: AtomicBool,
    config: Mutex<Config>,
    config_path: Option<PathBuf>,
}

impl Daemon {
    /// 어느 스레드가 패닉했더라도 데몬이 영영 답하지 않는 상태가 되면 안 된다.
    fn advisor(&self) -> MutexGuard<'_, ModelAdvisor> {
        self.advisor.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn config(&self) -> MutexGuard<'_, Config> {
        self.config.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, f: impl FnOnce(&mut Config)) {
        let mut c = self.config();
        f(&mut c);
        if let Some(p) = &self.config_path {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, c.to_ini());
        }
    }

    /// 디스크가 느려도 낱말에 답할 수 있게 모델은 내용을 만들 때만 잠근다. `advisor()`를 쥔 채 부르지 않는다.
    fn save_personal(&self) {
        let mut saved_at = self.saved_at.lock().unwrap_or_else(|e| e.into_inner());
        let file = self.advisor().model.as_ref().and_then(|m| m.personal_file().ok());
        if let (Some(f), Some(p)) = (file, &self.personal_path) {
            let _ = orot_advisor::write_personal(p, &f);
        }
        *saved_at = Some(Instant::now());
    }

    /// 앱에 답을 보낸 뒤에 부른다. 배운 말은 낱말마다 디스크에 쓰지 않는다.
    fn save_if_due(&self) {
        if self.save_due.swap(false, Ordering::Relaxed) {
            self.save_personal();
        }
    }

    fn save_is_old(&self) -> bool {
        const EVERY: Duration = Duration::from_secs(20);
        // 잠겨 있으면 지금 저장하는 중이다
        self.saved_at.try_lock().is_ok_and(|t| t.is_none_or(|t| t.elapsed() >= EVERY))
    }

    fn learned_words(&self) -> Vec<String> {
        let dump = self.advisor().model.as_ref().map(|m| m.dump_personal()).unwrap_or_default();
        dump.lines().filter_map(learned_row).collect()
    }

    /// 배운 단어 하나를, `None`이면 모두 지운다.
    fn forget(&self, word: Option<&str>) {
        let mut adv = self.advisor();
        if let Some(m) = adv.model.as_mut() {
            match word {
                Some(w) => {
                    m.remove_personal(w);
                }
                None => m.clear_personal(),
            }
        }
        drop(adv);
        self.save_personal();
    }

    /// 풀어 쓸 글이 비면 단어로, 아니면 상용구로 넣는다. 한 낱말이 아니면 false.
    #[cfg(any(windows, test))]
    fn add_word(&self, word: &str, expansion: &str) -> bool {
        let mut adv = self.advisor();
        let ok = adv.model.as_mut().is_some_and(|m| match expansion {
            "" => m.add_word(word),
            text => m.set_snippet(word, text),
        });
        drop(adv);
        self.save_personal();
        ok
    }

    #[cfg(any(windows, test))]
    fn remove_snippet(&self, key: &str) {
        let mut adv = self.advisor();
        if let Some(m) = adv.model.as_mut() {
            m.set_snippet(key, "");
        }
        drop(adv);
        self.save_personal();
    }

    /// 배운 말과 상용구 뒤에 설정을 `SET\t이름\t값`으로 붙인다. 맥에서 내보낸 파일과 모양이 같다.
    #[cfg(any(windows, test))]
    fn export(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        match self.advisor().model.as_ref() {
            Some(m) => m.save_personal(path)?,
            None => std::fs::write(path, "")?,
        }
        let mut f = std::fs::OpenOptions::new().append(true).open(path)?;
        for (k, v) in self.config().to_ini().lines().filter_map(|l| l.split_once('=')) {
            writeln!(f, "SET\t{k}\t{v}")?;
        }
        Ok(())
    }

    /// 말과 예외 앱은 지금 것에 더하고, 설정은 파일의 것으로 바꾼다. 오롯이 내보낸 파일이 아니면 false.
    #[cfg(any(windows, test))]
    fn import(&self, path: &Path) -> bool {
        const TAGS: [&str; 5] = ["WORD\t", "GUARD\t", "PAIR\t", "SNIP\t", "SET\t"];
        let Ok(text) = std::fs::read_to_string(path) else { return false };
        if !text.lines().any(|l| TAGS.iter().any(|t| l.starts_with(t))) {
            return false;
        }
        let mut adv = self.advisor();
        if adv.model.as_mut().is_some_and(|m| m.merge_personal(path).is_err()) {
            return false;
        }
        drop(adv);
        self.save_personal();
        let set: String = text
            .lines()
            .filter_map(|l| l.strip_prefix("SET\t")?.split_once('\t'))
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect();
        self.update(|c| {
            let mut new = Config::parse(&(c.to_ini() + &set));
            new.excluded.append(&mut c.excluded);
            new.excluded.sort();
            new.excluded.dedup();
            *c = new;
        });
        true
    }

    fn respond(&self, line: &str) -> Option<String> {
        let mut excluded = false;
        let mut reply = Response::default();
        match decode_request(line)? {
            Request::Hello { app } => {
                excluded = self.config().excluded.contains(&app);
            }
            Request::OpenMenu => {
                #[cfg(windows)]
                // 트레이와 같은 메뉴를 커서 위치에 띄운다
                post_to_tray(WM_TRAY, 0, windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONUP);
            }
            Request::ToggleManual => {
                self.update(|c| c.opts.manual_mode ^= true);
                #[cfg(windows)]
                post_to_tray(WM_MODE, self.config().opts.manual_mode as usize, 0);
            }
            Request::OnKey {
                keys,
                mode,
                manual_switch,
                profile,
            } => {
                reply.suggestion = self.ready_advisor().on_key(&AdvisorContext {
                    keys: &keys,
                    mode,
                    manual_switch,
                    prev_words: &[],
                    app_profile: profile,
                });
            }
            Request::WordEnd {
                keys,
                mode,
                manual_switch,
                profile,
                prev,
            } => {
                reply.suggestion = self.ready_advisor().on_word_end(&AdvisorContext {
                    keys: &keys,
                    mode,
                    manual_switch,
                    prev_words: &prev,
                    app_profile: profile,
                });
            }
            Request::Words { settle, words, mode, manual_switch, profile, prev } => {
                let ctx = AdvisorContext { keys: &[], mode, manual_switch, prev_words: &prev, app_profile: profile };
                let mut adv = self.ready_advisor();
                if settle {
                    reply.words = adv.on_words_end(&words, &ctx);
                } else {
                    reply.ambiguous = adv.is_ambiguous(&words, &ctx);
                }
            }
            Request::Tail { keys } => {
                reply.suggestion = self.ready_advisor().identifier_tail(&keys).map(|text| Suggestion {
                    text,
                    mode: Mode::Korean,
                    reason: SuggestionReason::MixedLang,
                    score: 1.0,
                });
            }
            Request::Candidates { text } => {
                let found = self.ready_advisor().candidates(&text);
                reply.candidates = found.into_iter().map(|c| (c.text, c.note)).collect();
            }
            Request::Reverted {
                keys,
                intended,
                by_lang_key,
                reason,
            } => {
                let mut adv = self.advisor();
                adv.feedback(if by_lang_key {
                    Feedback::RevertedByLangKey {
                        keys,
                        expected_mode: intended,
                        reason,
                    }
                } else {
                    Feedback::DeletedAfterAutoChange {
                        keys,
                        original_mode: intended,
                        reason,
                    }
                });
                self.save_due.store(true, Ordering::Relaxed);
            }
            Request::Accepted { keys, mode, text, prev, auto } => {
                let mut adv = self.ready_advisor();
                adv.feedback(Feedback::Accepted { keys, mode, text, prev, was_auto_changed: auto });
                if self.save_is_old() {
                    self.save_due.store(true, Ordering::Relaxed);
                }
            }
        }
        reply.opts = Opts { excluded, ..self.config().opts };
        Some(encode_response(&reply))
    }

    /// 지금 설정을 반영한 조언자
    fn ready_advisor(&self) -> MutexGuard<'_, ModelAdvisor> {
        let opts = self.config().opts;
        let mut adv = self.advisor();
        adv.auto_switch = opts.auto();
        adv.typo_fix = opts.typo();
        adv.set_layout(opts.layout());
        if let Some(m) = adv.model.as_mut() {
            m.set_learning(opts.learn_words);
            m.set_ja_options(opts.ja_enabled, opts.auto(), opts.auto());
            m.set_zh_options(opts.zh_enabled, opts.auto());
        }
        adv
    }
}

/// 설치본(`packs/` 디렉터리 또는 `model.orot`)과 내려받은 모델 중 새 버전을 고른다. 한쪽이 깨졌으면 다른 쪽을 쓴다.
fn load_newest_model(installed: &Path, downloaded: Option<&Path>) -> Option<Model> {
    let base_path = if installed.is_file() {
        let sibling_packs = installed.parent().map(|d| d.join("packs"));
        match sibling_packs {
            Some(p) if p.join("ko.opack").is_file() && p.join("en.opack").is_file() => p,
            _ => installed.to_path_buf(),
        }
    } else {
        installed.to_path_buf()
    };
    let base = Model::load_from_path(&base_path).ok();
    let user = downloaded.and_then(|p| Model::load_from_path(p).ok());
    match (base, user) {
        (Some(b), Some(u)) => Some(if is_newer_version(u.version(), b.version()) { u } else { b }),
        (b, u) => u.or(b),
    }
}

#[cfg(windows)]
fn ensure_single_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let Ok(h) = CreateMutexW(None, false, w!("Local\\OrotImeDaemon7")) else {
            return true;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return false;
        }
        // 핸들을 닫지 않아 프로세스가 끝날 때까지 유지된다
        let _ = h;
        true
    }
}

fn parse_ver_tuple(v: &str) -> Vec<u32> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .filter_map(|s| s.parse::<u32>().ok())
        .collect()
}

fn is_newer_version(cand: &str, cur: &str) -> bool {
    let a = parse_ver_tuple(cand);
    let b = parse_ver_tuple(cur);
    let n = a.len().max(b.len());
    for i in 0..n {
        let va = *a.get(i).unwrap_or(&0);
        let vb = *b.get(i).unwrap_or(&0);
        if va != vb {
            return va > vb;
        }
    }
    false
}

#[cfg(windows)]
static TRAY: std::sync::OnceLock<Arc<Daemon>> = std::sync::OnceLock::new();
/// 트레이 창 핸들. 0이면 아직 없다.
#[cfg(windows)]
static TRAY_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
#[cfg(windows)]
const WM_TRAY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;
/// 자동/수동을 단축키로 바꿨다. WPARAM이 1이면 수동
#[cfg(windows)]
const WM_MODE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 3;

/// 창은 트레이 스레드의 것이라 메시지로 부탁한다.
#[cfg(windows)]
fn post_to_tray(msg: u32, wparam: usize, lparam: u32) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
    let hwnd = TRAY_HWND.load(Ordering::Relaxed);
    if hwnd != 0 {
        let _ = unsafe { PostMessageW(HWND(hwnd as *mut _), msg, WPARAM(wparam), LPARAM(lparam as isize)) };
    }
}

/// 키를 받지 못하는 메뉴나 창은 밖을 눌러도 닫히지 않는다. 앞에 있는 앱이 아니면 윈도우가 앞으로 보내 주지
/// 않으므로, 움직임 없는 마우스 입력을 하나 보내 자격을 얻는다.
#[cfg(windows)]
unsafe fn bring_to_front(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT};
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    if !SetForegroundWindow(hwnd).as_bool() {
        SendInput(&[INPUT::default()], std::mem::size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// 이미 떠 있는 데몬에게 설정 창을 열게 한다 (시작 메뉴의 "오롯 설정").
#[cfg(windows)]
fn open_settings_in_running_daemon() {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, PostMessageW, ASFW_ANY, WM_LBUTTONUP,
    };
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if let Ok(hwnd) = FindWindowW(w!("OrotTrayClass"), PCWSTR::null()) {
            let _ = PostMessageW(hwnd, WM_TRAY, WPARAM(0), LPARAM(WM_LBUTTONUP as isize));
        }
    }
}

/// `orot-daemon.exe` 옆의 `Orot.ico`. 없으면 기본 아이콘.
#[cfg(windows)]
unsafe fn tray_icon(size: i32) -> windows::Win32::UI::WindowsAndMessaging::HICON {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        LoadIconW, LoadImageW, HICON, IDI_APPLICATION, IMAGE_ICON, LR_LOADFROMFILE,
    };
    use std::os::windows::ffi::OsStrExt;
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let path: Vec<u16> =
                exe.with_file_name("Orot.ico").as_os_str().encode_wide().chain([0]).collect();
            LoadImageW(
                None,
                PCWSTR(path.as_ptr()),
                IMAGE_ICON,
                size,
                size,
                LR_LOADFROMFILE,
            )
            .ok()
        })
        .map(|h| HICON(h.0))
        .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
}

#[cfg(windows)]
unsafe fn add_tray_icon(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NOTIFYICONDATAW,
    };
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: tray_icon(windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXSMICON)),
        ..Default::default()
    };
    for (d, s) in nid.szTip.iter_mut().zip("오롯 · 클릭하면 설정".encode_utf16()) {
        *d = s;
    }
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

/// 트레이 아이콘에 알림을 띄운다. 누르면 설정 창이 열린다.
#[cfg(windows)]
fn notify(title: &str, body: &str) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIF_INFO, NIM_MODIFY, NOTIFYICONDATAW};
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(TRAY_HWND.load(Ordering::Relaxed) as *mut _),
        uID: 1,
        uFlags: NIF_INFO,
        ..Default::default()
    };
    // 마지막 칸은 끝을 알리는 0으로 남긴다
    for (d, s) in nid.szInfoTitle[..63].iter_mut().zip(title.encode_utf16()) {
        *d = s;
    }
    for (d, s) in nid.szInfo[..255].iter_mut().zip(body.encode_utf16()) {
        *d = s;
    }
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

#[cfg(windows)]
fn spawn_tray_thread(daemon: Arc<Daemon>, open_settings: bool) {
    let _ = TRAY.set(daemon);

    std::thread::spawn(move || {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::Shell::{
            Shell_NotifyIconW, NIM_DELETE, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, IsDialogMessageW, PostQuitMessage,
            RegisterClassW, SendMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
            RegisterWindowMessageW, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
            TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP,
            WNDCLASSW, WINDOW_EX_STYLE, WINDOW_STYLE,
        };

        /// 탐색기가 다시 시작되면 오는 메시지. 그때 아이콘을 다시 넣지 않으면 사라진 채로 남는다.
        static TASKBAR_CREATED: std::sync::atomic::AtomicU32 =
            std::sync::atomic::AtomicU32::new(0);
        const ID_AUTO_MODE: usize = 1001;
        const ID_AUTO_SWITCH: usize = 1002;
        const ID_TYPO_FIX: usize = 1003;
        const ID_SETTINGS: usize = 1004;
        const ID_UPDATE: usize = 1005;
        const ID_QUIT: usize = 1006;

        unsafe extern "system" fn wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                    add_tray_icon(hwnd);
                    LRESULT(0)
                }
                WM_MODE => {
                    toast::show(if wparam.0 == 1 { w!("수동") } else { w!("자동") });
                    LRESULT(0)
                }
                WM_TRAY if matches!(lparam.0 as u32, WM_LBUTTONUP | NIN_BALLOONUSERCLICK) => {
                    settings_window::open();
                    LRESULT(0)
                }
                WM_TRAY if lparam.0 as u32 == WM_RBUTTONUP => {
                    if let (Ok(hmenu), Some(d)) = (CreatePopupMenu(), TRAY.get()) {
                        let o = d.config().opts;
                        let item = |id: usize, on: bool, text: PCWSTR| {
                            let check = if on { MF_CHECKED } else { MF_UNCHECKED };
                            let _ = AppendMenuW(hmenu, MF_STRING | check, id, text);
                        };
                        let line = || {
                            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                        };
                        item(ID_SETTINGS, false, w!("설정…"));
                        line();
                        item(ID_AUTO_MODE, !o.manual_mode, w!("자동 모드"));
                        item(ID_AUTO_SWITCH, o.auto_switch, w!("자동 한/영 전환"));
                        item(ID_TYPO_FIX, o.typo_fix, w!("두벌식 오타 교정"));
                        line();
                        item(ID_UPDATE, false, w!("업데이트 확인…"));
                        item(ID_QUIT, false, w!("오롯 종료"));

                        let mut pt = POINT::default();
                        let _ = GetCursorPos(&mut pt);
                        let before = GetForegroundWindow();
                        bring_to_front(hwnd);
                        let picked = TrackPopupMenu(
                            hmenu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            None,
                        );
                        let _ = DestroyMenu(hmenu);
                        SendMessageW(hwnd, WM_COMMAND, WPARAM(picked.0 as usize), LPARAM(0));
                        // 보이지 않는 이 창이 앞에 남으면 치던 앱에 글자가 들어가지 않는다
                        if GetForegroundWindow() == hwnd {
                            let _ = SetForegroundWindow(before);
                        }
                    }
                    LRESULT(0)
                }
                WM_COMMAND => {
                    let id = wparam.0 & 0xFFFF;
                    if let Some(d) = TRAY.get() {
                        match id {
                            ID_SETTINGS => settings_window::open(),
                            ID_AUTO_MODE => d.update(|c| c.opts.manual_mode ^= true),
                            ID_AUTO_SWITCH => d.update(|c| c.opts.auto_switch ^= true),
                            ID_TYPO_FIX => d.update(|c| c.opts.typo_fix ^= true),
                            ID_UPDATE => {
                                settings_window::open();
                                if !matches!(*update::state(), update::State::Available(_)) {
                                    update::advance(d);
                                }
                            }
                            ID_QUIT => {
                                let mut nid = NOTIFYICONDATAW {
                                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                                    hWnd: hwnd,
                                    uID: 1,
                                    ..Default::default()
                                };
                                let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
                                d.save_personal();
                                PostQuitMessage(0);
                                std::process::exit(0);
                            }
                            _ => {}
                        }
                    }
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("OrotTrayClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&wc);
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("Orot"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                hinst,
                None,
            ) else {
                return;
            };

            TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
            add_tray_icon(hwnd);
            if open_settings {
                settings_window::open();
            }

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
                // Tab 이동과 ESC로 닫기
                if settings_window::window()
                    .is_some_and(|w| IsDialogMessageW(w, &msg).as_bool())
                {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
}

#[cfg(windows)]
fn serve_windows_pipe(daemon: Arc<Daemon>) {
    use orot_tsf::{pipe, protocol::MAX_MSG};
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES,
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    // 권한을 좁히지 못하면 열지 않는다. 데몬이 없어도 입력은 된다.
    let (Some(name), Ok(sd)) = (pipe::name(), pipe::security_descriptor()) else {
        return;
    };
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: BOOL(0),
    };
    let make_pipe = |first: FILE_FLAGS_AND_ATTRIBUTES| unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | first,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            MAX_MSG as u32,
            MAX_MSG as u32,
            0,
            Some(&sa),
        )
    };

    // 다른 프로세스가 이름을 선점했으면 끼어들지 않는다
    let mut handle = make_pipe(FILE_FLAG_FIRST_PIPE_INSTANCE);
    if handle == INVALID_HANDLE_VALUE {
        return;
    }

    loop {
        let connected = unsafe {
            ConnectNamedPipe(handle, None).is_ok() || GetLastError() == ERROR_PIPE_CONNECTED
        };
        // 처리 전에 다음 인스턴스를 열어 두어 동시 접속 시 ERROR_PIPE_BUSY를 줄인다
        let next = make_pipe(FILE_FLAGS_AND_ATTRIBUTES(0));
        let raw = handle.0 as usize;
        if connected {
            let daemon = Arc::clone(&daemon);
            std::thread::spawn(move || unsafe {
                let h = HANDLE(raw as *mut c_void);
                let mut buf = [0u8; MAX_MSG];
                let mut n = 0u32;
                if ReadFile(h, Some(&mut buf), Some(&mut n), None).is_ok() {
                    let reply = std::str::from_utf8(&buf[..n as usize])
                        .ok()
                        .and_then(|line| daemon.respond(line));
                    if let Some(reply) = reply {
                        let mut written = 0u32;
                        let _ = WriteFile(h, Some(reply.as_bytes()), Some(&mut written), None);
                        let _ = FlushFileBuffers(h);
                    }
                }
                let _ = DisconnectNamedPipe(h);
                let _ = CloseHandle(h);
                daemon.save_if_due();
            });
        } else {
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        handle = next;
        while handle == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_millis(50));
            handle = make_pipe(FILE_FLAGS_AND_ATTRIBUTES(0));
        }
    }
}

fn main() {
    let arg = std::env::args().nth(1);
    #[cfg(windows)]
    let open_settings = arg.as_deref() == Some("--settings");
    #[cfg(windows)]
    {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
        };
        if !ensure_single_instance() {
            if open_settings {
                open_settings_in_running_daemon();
            }
            return;
        }
        // 고해상도 화면에서 설정 창과 메뉴가 흐려지지 않게 한다
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE) };
    }

    let installed = arg.filter(|a| a != "--settings").map(PathBuf::from).unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| {
                let dir = exe.parent()?;
                let packs = dir.join("packs");
                if packs.join("ko.opack").is_file() && packs.join("en.opack").is_file() {
                    Some(packs)
                } else {
                    Some(dir.join("model.orot"))
                }
            })
            .unwrap_or_else(|| "model.orot".into())
    });
    let user_dir = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Orot"));
    let file = |name: &str| user_dir.as_ref().map(|d| d.join(name));

    // 모델을 못 읽어도 떠 있어야 설정과 모델 업데이트가 된다
    let mut model = load_newest_model(&installed, file("model.orot").as_deref());
    let personal_path = file("personal.tsv");
    if let (Some(m), Some(p)) = (model.as_mut(), &personal_path) {
        let _ = m.load_personal(p);
    }
    let config_path = file("config.ini");
    let config = config_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|ini| Config::parse(&ini))
        .unwrap_or_default();
    let daemon = Arc::new(Daemon {
        advisor: Mutex::new(ModelAdvisor::new(model)),
        personal_path,
        saved_at: Mutex::new(None),
        save_due: AtomicBool::new(false),
        config: Mutex::new(config),
        config_path,
    });

    #[cfg(windows)]
    {
        spawn_tray_thread(Arc::clone(&daemon), open_settings);
        // 시작 15초 후 백그라운드에서 새 모델과 새 앱을 한 번 확인한다
        let bg = Arc::clone(&daemon);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            update::check_in_background(&bg);
        });
        serve_windows_pipe(daemon);
    }

    #[cfg(not(windows))]
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        if let Some(reply) = daemon.respond(&format!("{line}\n")) {
            let mut out = io::stdout();
            let _ = out.write_all(reply.as_bytes());
            let _ = out.flush();
        }
        daemon.save_if_due();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orot_core::{KeyEvent, KeyStroke};

    const SHIPPED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../models/model.orot");

    #[test]
    fn picks_newest_model_and_survives_a_broken_download() {
        assert!(is_newer_version("v6.10", "v6.9"));
        assert!(!is_newer_version("v6.3", "v6.3"));
        let dir = std::env::temp_dir().join(format!("orot_daemon_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("model.orot");
        std::fs::write(&bad, b"OROT3BIN").unwrap();
        assert!(load_newest_model(Path::new(SHIPPED), Some(&bad)).is_some());
        assert!(load_newest_model(&bad, None).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn daemon(model: Option<Model>, config: Config) -> Daemon {
        Daemon {
            advisor: Mutex::new(ModelAdvisor::new(model)),
            personal_path: None,
            saved_at: Mutex::new(None),
            save_due: AtomicBool::new(false),
            config: Mutex::new(config),
            config_path: None,
        }
    }

    fn opts(d: &Daemon, line: &str) -> Opts {
        orot_tsf::protocol::decode_response(&d.respond(line).unwrap()).unwrap().opts
    }

    #[test]
    fn answers_without_a_model() {
        let d = daemon(None, Config::default());
        assert_eq!(opts(&d, "W\t0d0k\t0\t0\t0\n"), Opts::default());
        assert!(opts(&d, "T\n").manual_mode);
        assert_eq!(d.respond("garbage"), None);
    }

    #[test]
    fn answers_while_saving_and_saves_after_the_reply() {
        let path = std::env::temp_dir().join(format!("orot_saving_{}.tsv", std::process::id()));
        let mut d = daemon(Some(Model::load_from_path(SHIPPED).unwrap()), Config::default());
        d.personal_path = Some(path.clone());
        let accepted = "A\t0t0j0d0u0s0d0l0r0k\t0\t0\t서연이가\n";
        let saving = d.saved_at.lock().unwrap();
        assert!(d.respond(accepted).is_some() && !d.save_due.load(Ordering::Relaxed));
        drop(saving);
        for _ in 0..2 {
            assert!(d.respond(accepted).is_some() && !path.exists());
        }
        d.save_if_due();
        assert!(std::fs::read_to_string(&path).unwrap().contains("서연이가"));
        std::fs::remove_file(&path).unwrap();
        assert!(d.respond(accepted).is_some());
        d.save_if_due();
        assert!(!path.exists()); // 20초가 지나지 않았다
    }

    #[test]
    fn words_snippets_and_settings_move_to_another_computer() {
        let load = |c| daemon(Some(Model::load_from_path(SHIPPED).unwrap()), c);
        let file = std::env::temp_dir().join(format!("orot_export_{}.tsv", std::process::id()));
        let a = load(Config::parse("sebeolsik=1\nexcluded=vim.exe\n"));
        assert!(a.add_word("오롯이", "") && a.add_word("ㅈㅅ", "죄송합니다") && !a.add_word("두 말", ""));
        a.export(&file).unwrap();

        let b = load(Config::parse("excluded=code.exe\n"));
        assert!(b.import(&file) && b.import(&file));
        assert_eq!(b.learned_words().len(), 2);
        assert!(b.learned_words().contains(&format!("ㅈㅅ\t{SNIPPET_MARK}죄송합니다")));
        assert_eq!(b.config().opts.ko_layout, 1);
        assert_eq!(b.config().excluded, ["code.exe", "vim.exe"]);
        b.remove_snippet("ㅈㅅ");
        assert_eq!(b.learned_words().len(), 1);

        std::fs::write(&file, "아무 글\n").unwrap();
        assert!(!b.import(&file));
        let _ = std::fs::remove_file(&file);
        let r = orot_tsf::protocol::decode_response(&b.respond("C\t학교\n").unwrap()).unwrap();
        assert!(r.candidates.iter().any(|c| c.0 == "學校"));
    }

    /// DLL과 데몬을 실제 모델로 이어 본다. 여러 어절을 함께 보고 정한다.
    #[test]
    fn client_and_daemon_settle_words_together() {
        static D: std::sync::OnceLock<Daemon> = std::sync::OnceLock::new();
        D.get_or_init(|| daemon(Some(Model::load_from_path(SHIPPED).unwrap()), Config::default()));
        for (keys, want) in [("a book ", "a book "), ("dkssud gktpdy ", "안녕 하세요 ")] {
            let mut c = orot_tsf::client::Client::new(|l| D.get()?.respond(l));
            let mut got = String::new();
            for ch in keys.chars() {
                let ev = if ch == ' ' { KeyEvent::Space } else { KeyEvent::Letter(KeyStroke::new(ch, false)) };
                got += &c.handle_key(ev).commit.unwrap_or_default();
            }
            got += &c.handle_key(KeyEvent::Enter).commit.unwrap_or_default();
            assert_eq!(got, want);
        }
    }

    /// 앱에서 확정한 말이 데몬까지 가서 배워지고, 끄면 멈춘다.
    #[test]
    fn words_typed_in_the_app_are_learned_by_the_daemon() {
        static D: std::sync::OnceLock<Daemon> = std::sync::OnceLock::new();
        let d = D.get_or_init(|| daemon(Some(Model::load_from_path(SHIPPED).unwrap()), Config::default()));
        let type_all = |keys: &str| {
            let mut c = orot_tsf::client::Client::new(|l| D.get()?.respond(l));
            c.refresh_opts();
            for ch in keys.chars() {
                c.handle_key(if ch == ' ' { KeyEvent::Space } else { KeyEvent::Letter(KeyStroke::new(ch, false)) });
            }
        };
        type_all("dkssud dkssud gktpdy ");
        assert!(d.learned_words().contains(&"안녕\t2회".to_string()), "{:?}", d.learned_words());
        d.forget(Some("안녕"));
        assert!(d.learned_words().is_empty());
        d.update(|c| c.opts.learn_words = false);
        type_all("dkssud dkssud gktpdy ");
        assert!(d.learned_words().is_empty());
    }

    #[test]
    fn config_survives_a_round_trip_and_bad_values() {
        let c = Config {
            opts: Opts {
                manual_mode: true,
                caps_double: false,
                toggle_key: ToggleKey::Ctrl,
                double_tap_ms: 450,
                ko_layout: 1,
                ..Opts::default()
            },
            excluded: vec!["code.exe".into(), "카카오톡.exe".into()],
        };
        assert_eq!(Config::parse(&c.to_ini()), c);
        // 이전 버전의 파일과 손으로 고친 값
        let old = Config::parse("typo_fix=0\ndouble_tap_ms=9\ntoggle_key=?\n???\n");
        assert!(!old.opts.typo_fix && old.opts.caps_double && old.excluded.is_empty());
        assert_eq!(old.opts.double_tap_ms, 150);
    }

    #[test]
    fn excluded_app_is_matched_by_exe_name() {
        for input in [r"C:\VS Code\Code.exe", "code", " \"Code.EXE\" "] {
            assert_eq!(exe_name(input).as_deref(), Some("code.exe"), "{input}");
        }
        assert_eq!(exe_name(r"C:\"), None);
        assert_eq!(exe_name("a|b"), None);
        let d = daemon(None, Config { excluded: vec!["code.exe".into()], ..Config::default() });
        assert!(opts(&d, "H\tcode.exe\n").excluded);
        assert!(!opts(&d, "H\tnotepad.exe\n").excluded);
    }

    #[test]
    fn learned_words_can_be_listed_and_removed() {
        let d = daemon(Some(Model::load_from_path(SHIPPED).unwrap()), Config::default());
        // 영문 git, 한글 rmfo를 자동 변환했다가 되돌림
        for line in ["F\t0g0i0t\t1\t1\t1\n", "F\t0r0m0f0o\t0\t1\t1\n"] {
            d.respond(line).unwrap();
        }
        let mut words = d.learned_words();
        words.sort();
        assert_eq!(words, ["git\t8회", "git\t영문 유지", "rmfo\t한글 유지", "그래\t8회"]);
        d.forget(Some("git"));
        let mut after = d.learned_words();
        after.sort();
        assert_eq!(after, ["rmfo\t한글 유지", "그래\t8회"]);
        d.forget(None);
        assert!(d.learned_words().is_empty());
    }
}
