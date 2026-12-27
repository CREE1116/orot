//! Windows Text Services Framework (TSF) COM DLL 실구현 (`#[cfg(windows)]`).
//!
//! 구성:
//!   - `OrotTextService`: `ITfTextInputProcessor`, `ITfKeyEventSink`, `ITfCompositionSink`
//!   - `OrotEditSession`: `ITfEditSession` (인라인 `ITfComposition` 갱신/확정)
//!   - `OrotClassFactory`: `IClassFactory`
//!   - `DllGetClassObject` / `DllCanUnloadNow` / `DllRegisterServer` / `DllUnregisterServer`
//!
//! 키는 앱 프로세스 안의 `client::Client`가 처리하고, 단어 끝의 모델 조언만 `pipe`로 데몬에 묻는다.
//! 이 DLL은 모든 앱에 로드되므로 여기서 난 패닉이 앱을 죽이지 않도록 콜백마다 `guarded`로 감싼다.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use orot_core::{EngineOutput, KeyEvent, Mode};
use windows::core::{implement, w, AsImpl, Interface, BSTR, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_INVALIDARG, HMODULE, HWND, LPARAM, MAX_PATH, POINT, RECT,
    S_FALSE, S_OK, WPARAM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IClassFactory, IClassFactory_Impl, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Input::Ime::{IMR_RECONVERTSTRING, RECONVERTSTRING};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, SendInput, ToUnicode, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY, VK_BACK, VK_CAPITAL,
    VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU, VK_PACKET, VK_RBUTTON, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetGUIThreadInfo, IsWindowUnicode, SendMessageW, GUITHREADINFO, GUI_INMENUMODE, GUI_POPUPMENUMODE,
    GUI_SYSTEMMENUMODE, WM_IME_REQUEST,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT, GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT, GUID_TFCAT_TIPCAP_UIELEMENTENABLED, GUID_TFCAT_TIP_KEYBOARD,
    ITfCategoryMgr, ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
    ITfContextComposition, ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl,
    ITfInputProcessorProfileMgr, ITfInputProcessorProfiles, ITfInsertAtSelection, ITfKeyEventSink,
    ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfRange, ITfTextInputProcessor,
    ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl, ITfTextInputProcessor_Impl,
    ITfThreadMgr, TF_AE_NONE, TF_ES_ASYNCDONTCARE, TF_ES_READWRITE, TF_ES_SYNC, TF_IAS_QUERYONLY,
    TF_SELECTION, TF_SELECTIONSTYLE,
    ITfCompartmentMgr,
    ITfInputScope,
    ITfLangBarItemButton,
    ITfLangBarItemMgr,
    InputScope,
    ITfSource,
    ITfThreadFocusSink,
    ITfThreadFocusSink_Impl,
    GUID_COMPARTMENT_EMPTYCONTEXT,
    GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_PROP_INPUTSCOPE,
    IS_PASSWORD,
    TF_DEFAULT_SELECTION,
    TF_ES_READ,
    TF_SD_READONLY,
    TF_TMAE_SECUREMODE,
};

use crate::client::Client;
use crate::keymap::{is_modifier, map_windows_key, VK_HANGUL, VK_HANJA};
use crate::lang_bar::{Indicator, ModeButton};
use crate::line::{Edit, Line};
use crate::menu;
use crate::pipe::{self, CallError};
use crate::protocol::ToggleKey;

fn diag_log(msg: &str) {
    if let Ok(tmp) = std::env::var("TEMP") {
        let p = std::path::PathBuf::from(tmp).join("orot_tsf.log");
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{}", msg);
        }
    }
}

/// 오롯 Windows TSF CLSID (고정 UUID)
pub const CLSID_OROT_TSF: GUID = GUID::from_u128(0x6f8b3c12_9e4a_4b1d_8a2e_7c5f1d3e9a01);
/// 오롯 한국어 단일 프로필 GUID
pub const GUID_OROT_PROFILE_KO: GUID = GUID::from_u128(0x6f8b3c12_9e4a_4b1d_8a2e_7c5f1d3e9a02);
const LANGID_KO_KR: u16 = 0x0412;

static DLL_HMODULE: AtomicUsize = AtomicUsize::new(0);
static LAST_RESPAWN_MS: AtomicU64 = AtomicU64::new(0);

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 커서 앞에서 문맥으로 읽는 최대 글자 수 (macOS와 같다)
const CONTEXT_CHARS: i32 = 64;
/// 한 번에 다시 바꿀 수 있는 선택 영역의 길이
const SELECTION_UNITS: usize = 201;

/// 패닉을 앱으로 내보내지 않고 `fallback`으로 바꾼다.
pub(crate) fn guarded<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        diag_log("panic contained");
        fallback
    })
}

/// `orot_tsf.dll`과 같은 폴더에 있는 `orot-daemon.exe`를 백그라운드로 자동 재시작(3초 쿨다운).
fn maybe_respawn_daemon() {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let prev = LAST_RESPAWN_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(prev) < 3_000 {
        return;
    }
    if LAST_RESPAWN_MS
        .compare_exchange(prev, now_ms, Ordering::SeqCst, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let mut path_buf = [0u16; MAX_PATH as usize];
    let hmod = HMODULE(DLL_HMODULE.load(Ordering::Relaxed) as *mut c_void);
    let len = unsafe { GetModuleFileNameW(hmod, &mut path_buf) as usize };
    if len == 0 {
        return;
    }
    let dll_path = PathBuf::from(String::from_utf16_lossy(&path_buf[..len]));
    let Some(dir) = dll_path.parent() else {
        return;
    };
    // 32비트 DLL은 x86 하위 폴더에 있고 데몬은 그 위에 있다
    let daemon_exe = [Some(dir), dir.parent()]
        .into_iter()
        .flatten()
        .map(|d| d.join("orot-daemon.exe"))
        .find(|p| p.exists());
    if let Some(daemon_exe) = daemon_exe {
        let _ = Command::new(daemon_exe)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

fn call_daemon(line: &str) -> Option<String> {
    match pipe::call(line) {
        Ok(reply) => Some(reply),
        Err(CallError::NoDaemon) => {
            maybe_respawn_daemon();
            None
        }
        Err(CallError::Failed) => None,
    }
}

/// 조합을 시작하기 전에 입력칸에서 읽어 오는 정보
#[derive(Default)]
struct Probe {
    password: bool,
    text_before: String,
    /// 선택한 글자. `ProbeSession::selection`일 때만 읽는다
    selected: String,
    /// 커서 바로 아래의 화면 좌표와 앱의 창
    below: Option<POINT>,
    window: Option<HWND>,
}

#[implement(ITfEditSession)]
struct ProbeSession {
    context: ITfContext,
    selection: bool,
    out: Rc<RefCell<Probe>>,
}

impl ITfEditSession_Impl for ProbeSession_Impl {
    fn DoEditSession(&self, ec: u32) -> windows::core::Result<()> {
        guarded(Ok(()), || unsafe {
            let mut sel = [TF_SELECTION::default()];
            let mut n = 0;
            self.context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut n)?;
            let Some(range) = std::mem::ManuallyDrop::take(&mut sel[0].range) else {
                return Ok(());
            };
            let mut out = self.out.borrow_mut();
            out.password = is_password(&self.context, ec, &range);
            if out.password {
                return Ok(());
            }
            if self.selection {
                if let Ok(view) = self.context.GetActiveView() {
                    let (mut r, mut clipped) = (RECT::default(), BOOL(0));
                    if view.GetTextExt(ec, &range, &mut r, &mut clipped).is_ok() && r.bottom > r.top {
                        out.below = Some(POINT { x: r.left, y: r.bottom });
                    }
                    out.window = view.GetWnd().ok().filter(|w| !w.is_invalid());
                }
                let mut buf = [0u16; SELECTION_UNITS];
                let mut len = 0;
                range.GetText(ec, 0, &mut buf, &mut len)?;
                // 버퍼가 찼으면 더 길게 고른 것이다. 잘린 글을 바꾸면 나머지가 사라진다
                if (len as usize) < buf.len() {
                    out.selected = String::from_utf16_lossy(&buf[..len as usize]);
                }
                return Ok(());
            }
            range.Collapse(ec, windows::Win32::UI::TextServices::TF_ANCHOR_START)?;
            let mut moved = 0;
            range.ShiftStart(ec, -CONTEXT_CHARS, &mut moved, std::ptr::null())?;
            let mut buf = [0u16; CONTEXT_CHARS as usize];
            let mut len = 0;
            range.GetText(ec, 0, &mut buf, &mut len)?;
            out.text_before = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
            Ok(())
        })
    }
}

unsafe fn is_password(ctx: &ITfContext, ec: u32, range: &ITfRange) -> bool {
    let scope = || -> windows::core::Result<ITfInputScope> {
        let value = ctx.GetAppProperty(&GUID_PROP_INPUTSCOPE)?.GetValue(ec, range)?;
        windows::core::IUnknown::try_from(&value)?.cast()
    };
    let Ok(scope) = scope() else {
        return false;
    };
    let mut list: *mut InputScope = std::ptr::null_mut();
    let mut n = 0;
    if scope.GetInputScopes(&mut list, &mut n).is_err() || list.is_null() {
        return false;
    }
    let found = std::slice::from_raw_parts(list, n as usize).contains(&IS_PASSWORD);
    CoTaskMemFree(Some(list as *const c_void));
    found
}

/// 글자를 받지 않는 곳인가 (브라우저의 비밀번호 칸, 메뉴, 읽기 전용 칸)
fn is_disabled(ctx: &ITfContext) -> bool {
    let read_only = unsafe { ctx.GetStatus() }.is_ok_and(|s| s.dwDynamicFlags & TF_SD_READONLY != 0);
    read_only || [GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_COMPARTMENT_EMPTYCONTEXT]
        .iter()
        .any(|id| unsafe {
            ctx.cast::<ITfCompartmentMgr>()
                .and_then(|m| m.GetCompartment(id))
                .and_then(|c| c.GetValue())
                .is_ok_and(|v| i32::try_from(&v).is_ok_and(|v| v != 0))
        })
}

/// TSF를 쓰지 않는 앱의 입력칸에는 글자가 없다. 그런 앱에는 IMM32의 재변환 요청으로 선택한 글자를 묻는다.
fn imm32_selection() -> Option<String> {
    unsafe {
        let hwnd = GetFocus();
        if hwnd.is_invalid() || !IsWindowUnicode(hwnd).as_bool() {
            return None;
        }
        let ask = |p: *mut c_void| {
            SendMessageW(hwnd, WM_IME_REQUEST, WPARAM(IMR_RECONVERTSTRING as usize), LPARAM(p as isize)).0
        };
        let size = usize::try_from(ask(std::ptr::null_mut())).ok().filter(|n| (32..=1 << 20).contains(n))?;
        let mut buf = vec![0u32; size.div_ceil(4)];
        (*buf.as_mut_ptr().cast::<RECONVERTSTRING>()).dwSize = size as u32;
        if ask(buf.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let r = buf.as_ptr().cast::<RECONVERTSTRING>().read_unaligned();
        // 길이는 글자 수, 위치는 바이트다. 앱이 준 값이므로 범위를 확인한다
        let (at, len) = (r.dwStrOffset as usize + r.dwCompStrOffset as usize, r.dwCompStrLen as usize);
        if len == 0 || len >= SELECTION_UNITS || at + len * 2 > buf.len() * 4 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(buf.as_ptr().cast::<u8>().add(at), len * 2);
        let units: Vec<u16> = bytes.chunks(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches(['\r', '\n']).to_string())
    }
}

/// 빈 문자열. `&[]`의 포인터는 유효한 주소가 아니라서 받는 쪽이 읽으면 죽을 수 있다.
fn empty() -> &'static [u16] {
    static NUL: [u16; 1] = [0];
    &NUL[..0]
}

/// 윈도우가 IMM32 앱에 대신 만들어 준 입력칸의 상태 값. 문서에 없고 실제 창에서 확인했다 (`examples/win_typing.rs`).
/// 앱이 한자 키를 받을 때마다 두 값 사이를 오간다.
const SD_IMM32: u32 = 0x4000_0000 | 0x8000_0000;

/// 우리가 보낸 키라는 표시. 실제 키보드에 없는 스캔 코드를 쓴다.
/// `dwExtraInfo`는 IMM32 앱에서 바로 앞 메시지의 값이 읽혀 쓸 수 없다.
const OUR_SCAN: u16 = 0x6F;
/// 보낸 키들의 끝을 알리는 키. 어떤 키보드에도 없고 앱에는 넘기지 않는다.
const VK_DONE: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

fn is_ours(wparam: WPARAM, lparam: LPARAM) -> bool {
    wparam.0 as u16 == VK_PACKET.0 || (lparam.0 >> 16 & 0xFF) as u16 == OUR_SCAN
}

/// 메뉴가 열려 있는가. 이때의 글자는 메뉴 항목을 고르는 키다 (Win+X 다음 I).
fn in_menu() -> bool {
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(0, &mut info) }.is_ok()
        && (info.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE)).0 != 0
}

/// 앞 글자를 지우고 `text`를 쓴 다음 `then`(가상 키, 플래그)을 누른다. 모두 못 보내면 false.
fn send_keys(delete: usize, text: &str, then: Option<(VIRTUAL_KEY, KEYBD_EVENT_FLAGS)>) -> bool {
    let none = KEYBD_EVENT_FLAGS(0);
    let keys: Vec<INPUT> = std::iter::repeat((VK_BACK, OUR_SCAN, none))
        .take(delete)
        .chain(text.encode_utf16().map(|u| (VIRTUAL_KEY(0), u, KEYEVENTF_UNICODE)))
        .chain(then.map(|(vk, flags)| (vk, OUR_SCAN, flags)))
        .chain([(VK_DONE, OUR_SCAN, none)])
        .flat_map(|(vk, scan, flags)| [(vk, scan, flags), (vk, scan, flags | KEYEVENTF_KEYUP)])
        .map(|(vk, scan, flags)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        })
        .collect();
    unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) as usize == keys.len() }
}

/// 글자를 넣을 자리. 일부 터미널은 첫 방법을 지원하지 않아 현재 선택 영역을 대신 쓴다.
unsafe fn caret_range(ctx: &ITfContext, ec: u32) -> windows::core::Result<ITfRange> {
    let query = ctx
        .cast::<ITfInsertAtSelection>()
        .and_then(|ias| ias.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, empty()));
    if query.is_ok() {
        return query;
    }
    let mut sel = [TF_SELECTION::default()];
    let mut n = 0;
    ctx.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut n)?;
    std::mem::ManuallyDrop::take(&mut sel[0].range).ok_or_else(|| E_FAIL.into())
}

#[implement(ITfEditSession)]
struct OrotEditSession {
    context: ITfContext,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    sink: ITfCompositionSink,
    commit: Option<String>,
    preedit: String,
    /// 조합이 한 글자이고 그 글자를 선택해 둔다. IMM32 앱에서는 이래야 조합이 유지된다.
    single: bool,
}

impl ITfEditSession_Impl for OrotEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> windows::core::Result<()> {
        guarded(Err(E_FAIL.into()), || unsafe {
            let mut comp = self.composition.borrow_mut().take();

            // 1) 확정 문자열(commit)이 있으면 현재 composition 범위에 쓰고 종료
            if let Some(ref commit_str) = self.commit {
                let wide: Vec<u16> = commit_str.encode_utf16().collect();
                if let Some(ref c) = comp {
                    let range = c.GetRange()?;
                    range.SetText(ec, 0, &wide)?;
                    let _ = range.Collapse(ec, windows::Win32::UI::TextServices::TF_ANCHOR_END);
                    let mut sel = TF_SELECTION {
                        range: std::mem::ManuallyDrop::new(Some(range)),
                        style: TF_SELECTIONSTYLE {
                            ase: TF_AE_NONE,
                            fInterimChar: BOOL(0),
                        },
                    };
                    let _ = self.context.SetSelection(ec, std::slice::from_ref(&sel));
                    std::mem::ManuallyDrop::drop(&mut sel.range);
                    let _ = c.EndComposition(ec);
                    comp = None;
                } else {
                    let inserted = self.context.cast::<ITfInsertAtSelection>().and_then(|ias| {
                        ias.InsertTextAtSelection(
                            ec,
                            windows::Win32::UI::TextServices::INSERT_TEXT_AT_SELECTION_FLAGS(0),
                            &wide,
                        )
                    });
                    // 넣고도 범위를 돌려주지 않으면 성공 코드가 담긴 Err가 된다. 그때 또 넣으면 두 번 들어간다.
                    if inserted.is_err_and(|e| e.code().is_err()) {
                        caret_range(&self.context, ec)?.SetText(ec, 0, &wide)?;
                    }
                }
            }

            // 2) preedit 갱신 또는 종료
            if !self.preedit.is_empty() {
                let wide: Vec<u16> = self.preedit.encode_utf16().collect();
                let active_comp = if let Some(c) = comp.take() {
                    c
                } else {
                    let cc: ITfContextComposition = self.context.cast()?;
                    let range = caret_range(&self.context, ec)?;
                    cc.StartComposition(ec, &range, &self.sink)?
                };
                let range = active_comp.GetRange()?;
                range.SetText(ec, 0, &wide)?;
                let end_range = range.Clone()?;
                if !self.single {
                    let _ = end_range.Collapse(ec, windows::Win32::UI::TextServices::TF_ANCHOR_END);
                }
                let mut sel = TF_SELECTION {
                    range: std::mem::ManuallyDrop::new(Some(end_range)),
                    style: TF_SELECTIONSTYLE {
                        ase: TF_AE_NONE,
                        fInterimChar: self.single.into(),
                    },
                };
                let _ = self.context.SetSelection(ec, std::slice::from_ref(&sel));
                std::mem::ManuallyDrop::drop(&mut sel.range);
                *self.composition.borrow_mut() = Some(active_comp);
            } else if let Some(c) = comp.take() {
                let range = c.GetRange()?;
                let _ = range.SetText(ec, 0, empty());
                let _ = c.EndComposition(ec);
            }
            Ok(())
        })
    }
}

#[implement(ITfTextInputProcessor, ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink, ITfThreadFocusSink)]
pub struct OrotTextService {
    client_id: Cell<u32>,
    thread_mgr: RefCell<Option<ITfThreadMgr>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    client: Rc<RefCell<Client>>,
    indicator: Rc<Indicator>,
    button: RefCell<Option<ITfLangBarItemButton>>,
    /// 앱이 앞으로 나올 때를 알려 주는 연결
    focus_cookie: Cell<Option<u32>>,
    /// 커서가 옮겨졌을 수 있어 다음 단어 전에 앞 문맥을 다시 읽어야 하는가
    needs_context: Cell<bool>,
    /// `OnTestKeyDown`에서 읽은 비밀번호 칸 여부. 바로 뒤따르는 `OnKeyDown`이 한 번만 쓴다.
    probed_password: Cell<Option<bool>>,
    /// 커서를 옮기지 않았는데 앱이 조합을 끝낸 횟수. 조합이 다음 키까지 살아 있으면 0으로 돌린다.
    cut_off: Cell<u8>,
    line: RefCell<Line>,
    /// 보냈지만 아직 앱에 닿지 않은 키 묶음 수
    in_flight: Cell<usize>,
    /// 후보 메뉴가 열려 있는가. 그동안의 키는 메뉴의 것이다
    picking: Cell<bool>,
    /// 마지막 키를 처리할 때의 마우스 버튼 상태
    buttons: Cell<[bool; 3]>,
}

impl OrotTextService {
    fn new() -> Self {
        Self {
            client_id: Cell::new(0),
            thread_mgr: RefCell::new(None),
            composition: Rc::new(RefCell::new(None)),
            client: Rc::new(RefCell::new(Client::new(call_daemon))),
            indicator: Rc::default(),
            button: RefCell::new(None),
            focus_cookie: Cell::new(None),
            needs_context: Cell::new(true),
            probed_password: Cell::new(None),
            cut_off: Cell::new(0),
            line: RefCell::default(),
            in_flight: Cell::new(0),
            picking: Cell::new(false),
            buttons: Cell::default(),
        }
    }

    /// 한/영과 자동/수동을 작업 표시줄에 맞춘다.
    fn show_state(&self) {
        let shown = self.client.borrow().shown();
        self.indicator.show(shown);
    }

    /// 다른 앱이나 메뉴에서 바꾼 설정을 받아 온다.
    fn refresh_state(&self) {
        guarded((), || {
            if let Ok(mut c) = self.client.try_borrow_mut() {
                c.refresh_opts();
            }
            self.show_state();
        });
    }

    fn is_composing(&self) -> bool {
        self.client.borrow_mut().engine().is_composing()
    }

    /// 조합을 버리고 앱 쪽 상태에 맞춘다 (글자는 앱에 이미 남아 있다).
    fn drop_composition(&self) {
        let old = self.composition.borrow_mut().take();
        drop(old);
        self.line.take();
        self.needs_context.set(true);
        if let Ok(mut c) = self.client.try_borrow_mut() {
            c.engine().abandon();
        }
    }

    /// 지난 키 뒤로 마우스를 눌렀는가
    fn clicked(&self) -> bool {
        let now = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|b| unsafe { GetKeyState(b.0 as i32) } & 1 != 0);
        self.buttons.replace(now) != now
    }

    /// 한 글자만 조합할 수 있는 입력칸인가. 윈도우의 표시가 없어도 두 번 이어서 끊기면 그렇게 본다.
    fn is_single(&self, ctx: &ITfContext) -> bool {
        self.cut_off.get() >= 2
            || unsafe { ctx.GetStatus() }.is_ok_and(|s| s.dwDynamicFlags & SD_IMM32 != 0)
    }

    /// 써넣은 글자는 조합이 아니라서 마우스로 커서를 옮겨도 앱이 알려 주지 않는다. 엉뚱한 곳을 지우지 않게 손을 뗀다.
    fn forget_if_clicked(&self) {
        let written = !self.line.borrow().written.is_empty();
        if self.clicked() && written {
            self.drop_composition();
        }
    }

    fn read(&self, ctx: &ITfContext, selection: bool) -> Probe {
        let out = Rc::new(RefCell::new(Probe::default()));
        let session: ITfEditSession = ProbeSession { context: ctx.clone(), selection, out: Rc::clone(&out) }.into();
        let _ = unsafe { ctx.RequestEditSession(self.client_id.get(), &session, TF_ES_SYNC | TF_ES_READ) };
        out.take()
    }

    /// 선택한 글자와 메뉴를 열 자리
    fn read_selection(&self, ctx: &ITfContext) -> Probe {
        let mut p = self.read(ctx, true);
        if !p.password && self.is_single(ctx) {
            p.selected = imm32_selection().unwrap_or_default();
        }
        p
    }

    /// 한자 키로 바꿀 글자가 있는가: 조합 중이거나 글자를 선택했을 때
    fn has_source(&self, ctx: Option<&ITfContext>) -> bool {
        self.is_composing() || ctx.is_some_and(|c| !is_disabled(c) && !self.read_selection(c).selected.is_empty())
    }

    /// 후보를 보여 주고 고른 것으로 바꾼다.
    fn pick(&self, sink: ITfCompositionSink, ctx: &ITfContext) {
        let probe = self.read_selection(ctx);
        let composing = self.client.borrow_mut().engine().current_preedit();
        let source = if composing.is_empty() { probe.selected } else { composing.clone() };
        let items = if source.is_empty() { Vec::new() } else { self.client.borrow_mut().candidates(&source) };
        if items.is_empty() {
            return;
        }
        self.picking.set(true);
        let picked = menu::choose(&items, probe.below, probe.window);
        self.picking.set(false);
        let Some((text, _)) = picked.map(|i| items[i].clone()) else { return };
        // 메뉴가 열린 사이에 앱이 조합을 끝냈으면 바꿀 자리를 알 수 없다
        if self.client.borrow_mut().engine().current_preedit() != composing {
            return;
        }
        if !composing.is_empty() {
            self.client.borrow_mut().engine().replace_composition(&text);
            self.show_state();
        }
        if self.is_single(ctx) {
            let mode = self.client.borrow_mut().engine().mode();
            let out = EngineOutput { commit: Some(text), preedit: String::new(), mode, consume_key: true, sync_mode_icon: true };
            self.key_down_single(sink, ctx, WPARAM(0), LPARAM(0), out);
            return;
        }
        self.edit(sink, ctx, Some(text), String::new(), false);
    }

    /// 비밀번호 칸이면 true. 처음 조합할 때 커서 앞 문맥도 함께 읽어 둔다.
    fn probe(&self, ctx: &ITfContext) -> bool {
        if is_disabled(ctx) {
            return true;
        }
        let probe = self.read(ctx, false);
        if !probe.password && self.needs_context.replace(false) && !probe.text_before.is_empty() {
            self.client
                .borrow_mut()
                .engine()
                .sync_context_before_cursor(&probe.text_before);
        }
        probe.password
    }

    fn key_event_from_win(&self, wparam: WPARAM, lparam: LPARAM) -> Option<KeyEvent> {
        unsafe {
            let down = |vk: u16| (GetKeyState(vk as i32) as u16 & 0x8000) != 0;
            let vk = (wparam.0 & 0xFFFF) as u16;
            if [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| down(k.0)) {
                // 단축키는 조합을 확정한 뒤 앱으로 보낸다
                return (!is_modifier(vk)).then_some(KeyEvent::NavOrBoundary);
            }
            let shift = down(VK_SHIFT.0);
            let caps = (GetKeyState(VK_CAPITAL.0 as i32) as u16 & 0x0001) != 0;
            let sc = ((lparam.0 >> 16) & 0xFF) as u32;
            let mut kbd = [0u8; 256];
            if shift {
                kbd[VK_SHIFT.0 as usize] = 0x80;
            }
            let mut buf = [0u16; 4];
            let translated = if ToUnicode(vk as u32, sc, Some(&kbd), &mut buf, 0) == 1 {
                char::from_u32(buf[0] as u32)
            } else {
                None
            };
            let mut client = self.client.borrow_mut();
            let opts = client.opts();
            let korean = client.engine().mode() == Mode::Korean;
            map_windows_key(vk, lparam.0, shift, caps, korean, opts.caps_double, translated, opts.is_sebeolsik())
                .map(|e| client.engine().resolve(e))
        }
    }

    /// Ctrl + 한/영으로 자동/수동을 바꾸도록 설정했고 지금 그 키인가
    fn is_manual_toggle(&self, wparam: WPARAM) -> bool {
        (wparam.0 & 0xFFFF) as u16 == VK_HANGUL
            && unsafe { GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000 != 0 }
            && self.client.borrow().opts().toggle_key == ToggleKey::Ctrl
    }

    /// 앱이 키를 먼저 물어볼 때. 우리가 가져갈 키면 true.
    fn test_key(&self, ctx: Option<&ITfContext>, wparam: WPARAM, lparam: LPARAM) -> bool {
        self.probed_password.set(None);
        if is_ours(wparam, lparam) {
            return wparam.0 as u16 == VK_DONE.0;
        }
        if self.picking.get() {
            return false;
        }
        self.forget_if_clicked();
        if wparam.0 as u16 == VK_HANJA {
            return self.has_source(ctx);
        }
        if self.is_manual_toggle(wparam) {
            return true;
        }
        let Some(event) = self.key_event_from_win(wparam, lparam) else {
            return false;
        };
        if self.is_composing() || event == KeyEvent::LangSwitch || self.in_flight.get() > 0 {
            return true;
        }
        if matches!(event, KeyEvent::Letter(_)) && self.client.borrow().passes_letters() {
            self.needs_context.set(true);
            return false;
        }
        if in_menu() {
            return false;
        }
        if matches!(event, KeyEvent::Letter(_) | KeyEvent::ForcedPunct(_)) {
            let password = ctx.map_or(true, |c| self.probe(c)); // 입력칸이 없으면 앱에 넘긴다
            self.probed_password.set(Some(password));
            return !password;
        }
        // 조합 밖의 경계 키는 앱이 직접 받지만(터미널 호환), 엔진도 알아야 한다: ESC 영문 전환, 줄바꿈, `/`
        self.boundary_moved(event);
        self.client.borrow_mut().handle_key(event);
        self.show_state();
        false
    }

    fn boundary_moved(&self, event: KeyEvent) {
        if event == KeyEvent::NavOrBoundary {
            self.needs_context.set(true);
        }
    }

    fn key_down(
        &self,
        sink: ITfCompositionSink,
        ctx: &ITfContext,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> bool {
        if is_ours(wparam, lparam) {
            if wparam.0 as u16 != VK_DONE.0 {
                return false;
            }
            self.in_flight.set(self.in_flight.get().saturating_sub(1));
            let tail = self.line.borrow().tail.clone();
            if self.in_flight.get() == 0 && !tail.is_empty() {
                self.edit(sink, ctx, None, tail, true);
            }
            return true;
        }
        if self.picking.get() {
            return false;
        }
        self.forget_if_clicked();
        if wparam.0 as u16 == VK_HANJA {
            let found = self.has_source(Some(ctx));
            if found && lparam.0 & (1 << 30) == 0 {
                let ctx = ctx.clone();
                // 앱이 입력기를 끄더라도 `sink`가 서비스를 붙들고 있다
                menu::later(move || {
                    let service: &OrotTextService = unsafe { sink.as_impl() };
                    service.pick(sink.clone(), &ctx);
                });
            }
            return found;
        }
        if self.is_manual_toggle(wparam) {
            // 누르고 있을 때의 반복 입력은 무시한다
            if lparam.0 & (1 << 30) == 0 {
                self.client.borrow_mut().toggle_manual();
                self.show_state();
            }
            return true;
        }
        let Some(event) = self.key_event_from_win(wparam, lparam) else {
            return false;
        };
        if !self.is_composing() && event != KeyEvent::LangSwitch {
            let password = self.probed_password.take().unwrap_or_else(|| self.probe(ctx));
            if password {
                return false;
            }
        }
        self.boundary_moved(event);
        let out = self.client.borrow_mut().handle_key(event);
        self.show_state();
        let consumed = out.consume_key;
        if self.is_single(ctx) {
            return self.key_down_single(sink, ctx, wparam, lparam, out);
        }
        if out.commit.is_none() && out.preedit.is_empty() && self.composition.borrow().is_none() {
            return consumed;
        }
        if self.composition.borrow().is_some() {
            self.cut_off.set(0);
        }
        self.edit(sink, ctx, out.commit, out.preedit, false) && consumed
    }

    /// 한 글자만 조합할 수 있는 앱. 고칠 곳이 없으면 보통처럼 편집하고, 있으면 키를 보내 지우고 다시 쓴다.
    fn key_down_single(
        &self,
        sink: ITfCompositionSink,
        ctx: &ITfContext,
        wparam: WPARAM,
        lparam: LPARAM,
        out: EngineOutput,
    ) -> bool {
        let old_tail = self.line.borrow().tail.clone();
        let mut edit = self.line.borrow_mut().update(out.commit.as_deref().unwrap_or(""), &out.preedit);
        let tail = self.line.borrow().tail.clone();
        let composing = self.composition.borrow().is_some();
        // 물어볼 때 가져가겠다고 한 키는 이제 와서 넘겨도 앱에 닿지 않는다. 고친 글자 뒤에 다시 보낸다.
        let then = (!out.consume_key).then(|| {
            let extended = if lparam.0 & (1 << 24) != 0 { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
            (VIRTUAL_KEY(wparam.0 as u16), extended)
        });
        let shortcut = [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|k| unsafe { GetKeyState(k.0 as i32) } < 0);
        if self.in_flight.get() == 0 && (edit.delete == 0 || shortcut) {
            let (commit, tail) = if edit.delete == 0 {
                (edit.text, tail)
            } else {
                // Ctrl을 누른 채 보낸 백스페이스는 낱말을 통째로 지운다. 친 그대로 둔다.
                (old_tail, String::new())
            };
            edit = Edit::default();
            let commit = (!commit.is_empty()).then_some(commit);
            if (commit.is_some() || !tail.is_empty() || composing) && !self.edit(sink, ctx, commit, tail, true) {
                return false;
            }
            if then.is_none() {
                return true;
            }
        } else if composing {
            self.edit(sink, ctx, None, String::new(), true);
        }
        if !send_keys(edit.delete, &edit.text, then) {
            diag_log("SendInput failed");
            self.drop_composition();
            return out.consume_key;
        }
        self.in_flight.set(self.in_flight.get() + 1);
        true
    }

    /// 앱의 글자를 고친다. 앱이 거절하면 조합을 버리고 false.
    fn edit(
        &self,
        sink: ITfCompositionSink,
        ctx: &ITfContext,
        commit: Option<String>,
        preedit: String,
        single: bool,
    ) -> bool {
        let session: ITfEditSession = OrotEditSession {
            context: ctx.clone(),
            composition: Rc::clone(&self.composition),
            sink,
            commit,
            preedit,
            single,
        }
        .into();
        // 바깥 Err = 요청 거절, 안쪽 Err = 편집 세션 실패
        let request = |flags| unsafe {
            ctx.RequestEditSession(self.client_id.get(), &session, flags)
                .and_then(|hr| hr.ok())
        };
        let result = request(TF_ES_SYNC | TF_ES_READWRITE)
            .or_else(|_| request(TF_ES_ASYNCDONTCARE | TF_ES_READWRITE));
        if let Err(e) = result {
            // 화면에 넣지 못한 글자를 삼키지 말고 키를 앱에 넘긴다
            diag_log(&format!("RequestEditSession err={e:?}"));
            self.drop_composition();
            return false;
        }
        true
    }

    fn add_mode_button(&self, tm: &ITfThreadMgr) -> windows::core::Result<()> {
        let button: ITfLangBarItemButton = ModeButton {
            indicator: Rc::clone(&self.indicator),
            client: Rc::clone(&self.client),
        }
        .into();
        unsafe { tm.cast::<ITfLangBarItemMgr>()?.AddItem(&button)? };
        *self.button.borrow_mut() = Some(button);
        Ok(())
    }
}

impl ITfTextInputProcessor_Impl for OrotTextService_Impl {
    fn Activate(&self, ptim: Option<&ITfThreadMgr>, tid: u32) -> windows::core::Result<()> {
        diag_log(&format!("Activate tid={tid}"));
        let Some(tm) = ptim else {
            return Err(E_INVALIDARG.into());
        };
        self.client_id.set(tid);
        *self.thread_mgr.borrow_mut() = Some(tm.clone());
        unsafe {
            let ks: ITfKeystrokeMgr = tm.cast()?;
            let sink: ITfKeyEventSink = self.cast()?;
            let res = ks.AdviseKeyEventSink(tid, &sink, true);
            diag_log(&format!("AdviseKeyEventSink res={:?}", res));
            res?;
        }
        if let Err(e) = self.indicator.attach(tm, tid) {
            diag_log(&format!("compartment err={e:?}"));
        }
        // 표시가 안 되더라도 입력은 되어야 하므로 실패해도 활성화한다
        if let Err(e) = self.add_mode_button(tm) {
            diag_log(&format!("AddItem err={e:?}"));
        }
        let focus = unsafe {
            self.cast::<ITfThreadFocusSink>()
                .and_then(|sink| tm.cast::<ITfSource>()?.AdviseSink(&ITfThreadFocusSink::IID, &sink))
        };
        match focus {
            Ok(cookie) => self.focus_cookie.set(Some(cookie)),
            Err(e) => diag_log(&format!("focus sink err={e:?}")),
        }
        self.refresh_state();
        Ok(())
    }

    fn Deactivate(&self) -> windows::core::Result<()> {
        let tm = self.thread_mgr.borrow_mut().take();
        let button = self.button.borrow_mut().take();
        self.indicator.detach();
        if let Some(tm) = tm {
            unsafe {
                if let (Some(b), Ok(m)) = (button, tm.cast::<ITfLangBarItemMgr>()) {
                    let _ = m.RemoveItem(&b);
                }
                if let (Some(cookie), Ok(source)) = (self.focus_cookie.take(), tm.cast::<ITfSource>()) {
                    let _ = source.UnadviseSink(cookie);
                }
                if let Ok(ks) = tm.cast::<ITfKeystrokeMgr>() {
                    let _ = ks.UnadviseKeyEventSink(self.client_id.get());
                }
            }
        }
        guarded((), || self.drop_composition());
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for OrotTextService_Impl {
    fn ActivateEx(
        &self,
        ptim: Option<&ITfThreadMgr>,
        tid: u32,
        dwflags: u32,
    ) -> windows::core::Result<()> {
        // 로그인·UAC 화면에서는 SYSTEM 권한으로 돈다. 데몬을 찾거나 띄우지 않고 두벌식만 쓴다.
        if dwflags & TF_TMAE_SECUREMODE != 0 {
            *self.client.borrow_mut() = Client::new(|_| None);
        }
        self.Activate(ptim, tid)
    }
}

/// 입력칸이 그대로면 `OnSetFocus`는 오지 않는다. 앱이 다시 앞으로 나온 것은 여기로만 안다.
impl ITfThreadFocusSink_Impl for OrotTextService_Impl {
    fn OnSetThreadFocus(&self) -> windows::core::Result<()> {
        self.refresh_state();
        Ok(())
    }

    fn OnKillThreadFocus(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

impl ITfKeyEventSink_Impl for OrotTextService_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> windows::core::Result<()> {
        guarded((), || {
            if self.is_composing() {
                self.drop_composition();
            }
            self.needs_context.set(true);
            self.line.take();
            self.in_flight.set(0);
            self.cut_off.set(0);
            if fforeground.as_bool() {
                self.client.borrow_mut().refresh_opts();
                self.show_state();
            }
        });
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::core::Result<BOOL> {
        Ok(guarded(false, || self.test_key(pic, wparam, lparam)).into())
    }

    fn OnTestKeyUp(
        &self,
        _pic: Option<&ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> windows::core::Result<BOOL> {
        Ok(BOOL(0))
    }

    fn OnKeyDown(
        &self,
        pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::core::Result<BOOL> {
        let Some(ctx) = pic else {
            return Ok(BOOL(0));
        };
        let sink: ITfCompositionSink = unsafe { self.cast()? };
        Ok(guarded(false, || self.key_down(sink, ctx, wparam, lparam)).into())
    }

    fn OnKeyUp(
        &self,
        _pic: Option<&ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> windows::core::Result<BOOL> {
        Ok(BOOL(0))
    }

    fn OnPreservedKey(
        &self,
        _pic: Option<&ITfContext>,
        _rguid: *const GUID,
    ) -> windows::core::Result<BOOL> {
        Ok(BOOL(0))
    }
}

impl ITfCompositionSink_Impl for OrotTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        _pcomposition: Option<&ITfComposition>,
    ) -> windows::core::Result<()> {
        guarded((), || {
            if !self.clicked() {
                self.cut_off.set(self.cut_off.get().saturating_add(1));
            }
            self.drop_composition();
        });
        Ok(())
    }
}

#[implement(IClassFactory)]
struct OrotClassFactory;

impl IClassFactory_Impl for OrotClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if punkouter.is_some() {
            return Err(E_INVALIDARG.into());
        }
        let svc: ITfTextInputProcessorEx = OrotTextService::new().into();
        unsafe { svc.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, _flock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(
    hinst: HMODULE,
    reason: u32,
    _reserved: *mut c_void,
) -> BOOL {
    if reason == 1 {
        DLL_HMODULE.store(hinst.0 as usize, Ordering::Relaxed);
    }
    BOOL(1)
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_INVALIDARG;
    }
    if *rclsid != CLSID_OROT_TSF {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = OrotClassFactory.into();
    factory.query(riid, ppv)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

fn clsid_reg_path() -> Vec<u16> {
    "CLSID\\{6F8B3C12-9E4A-4B1D-8A2E-7C5F1D3E9A01}\0"
        .encode_utf16()
        .collect()
}

fn inproc_reg_path() -> Vec<u16> {
    "CLSID\\{6F8B3C12-9E4A-4B1D-8A2E-7C5F1D3E9A01}\\InprocServer32\0"
        .encode_utf16()
        .collect()
}

#[no_mangle]
pub unsafe extern "system" fn DllRegisterServer() -> HRESULT {
    let mut path_buf = [0u16; MAX_PATH as usize];
    let hmod = HMODULE(DLL_HMODULE.load(Ordering::Relaxed) as *mut c_void);
    let len = GetModuleFileNameW(hmod, &mut path_buf) as usize;
    if len == 0 {
        return E_FAIL;
    }
    // ARM용 orot_arm64.dll로 불려도 두 구조를 다 받는 orot_tsf.dll을 등록한다 (windows/build-arm64x.ps1)
    let own = PathBuf::from(String::from_utf16_lossy(&path_buf[..len]));
    let dll_path: Vec<u16> =
        own.with_file_name("orot_tsf.dll").to_string_lossy().encode_utf16().chain([0]).collect();

    // 1) HKCR\CLSID\{...}\InprocServer32 등록
    let mut hkey = HKEY::default();
    let sub = inproc_reg_path();
    if RegCreateKeyExW(
        HKEY_CLASSES_ROOT,
        PCWSTR(sub.as_ptr()),
        0,
        None,
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        None,
        &mut hkey,
        None,
    )
    .is_err()
    {
        return E_FAIL;
    }
    let bytes = std::slice::from_raw_parts(dll_path.as_ptr() as *const u8, dll_path.len() * 2);
    let _ = RegSetValueExW(hkey, PCWSTR::null(), 0, REG_SZ, Some(bytes));
    let model: Vec<u16> = "Apartment\0".encode_utf16().collect();
    let mbytes = std::slice::from_raw_parts(model.as_ptr() as *const u8, model.len() * 2);
    let _ = RegSetValueExW(hkey, w!("ThreadingModel"), 0, REG_SZ, Some(mbytes));
    let _ = RegCloseKey(hkey);

    // 2) TSF TIP 본체 등록(Register) + 한국어 프로필 등록 + 카테고리 등록
    if let Ok(ip_old) = CoCreateInstance::<_, ITfInputProcessorProfiles>(
        &CLSID_TF_InputProcessorProfiles,
        None,
        CLSCTX_INPROC_SERVER,
    ) {
        let _ = ip_old.Register(&CLSID_OROT_TSF);
    }
    let Ok(profiles): windows::core::Result<ITfInputProcessorProfileMgr> =
        CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
    else {
        return E_FAIL;
    };
    // 입력기 목록(Win+Space)에 보일 아이콘. DLL에는 아이콘 리소스가 없다.
    let dll = PathBuf::from(String::from_utf16_lossy(&path_buf[..len]));
    let icon: Vec<u16> = dll
        .ancestors()
        .skip(1)
        .take(2)
        .map(|d| d.join("Orot.ico"))
        .find(|p| p.exists())
        .unwrap_or(dll.clone())
        .to_string_lossy()
        .encode_utf16()
        .collect();
    let desc: Vec<u16> = "오롯 (Orot)".encode_utf16().collect();
    if profiles
        .RegisterProfile(
            &CLSID_OROT_TSF,
            LANGID_KO_KR,
            &GUID_OROT_PROFILE_KO,
            &desc,
            &icon,
            0,
            None,
            0,
            true,
            0,
        )
        .is_err()
    {
        return E_FAIL;
    }
    if let Ok(cat_mgr) =
        CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)
    {
        for cat in [
            GUID_TFCAT_TIP_KEYBOARD,
            GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
            GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
            GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
            GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
            GUID_TFCAT_TIPCAP_SECUREMODE,
        ] {
            let _ = cat_mgr.RegisterCategory(&CLSID_OROT_TSF, &cat, &CLSID_OROT_TSF);
        }
    }
    S_OK
}

#[no_mangle]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    if let Ok(profiles) = CoCreateInstance::<_, ITfInputProcessorProfileMgr>(
        &CLSID_TF_InputProcessorProfiles,
        None,
        CLSCTX_INPROC_SERVER,
    ) {
        let _ = profiles.UnregisterProfile(&CLSID_OROT_TSF, LANGID_KO_KR, &GUID_OROT_PROFILE_KO, 0);
    }
    let root = clsid_reg_path();
    let _ = RegDeleteTreeW(HKEY_CLASSES_ROOT, PCWSTR(root.as_ptr()));
    S_OK
}

// 미사용 경고 방지 (추후 앱 컨텍스트 확장 시 사용)
#[allow(dead_code)]
fn _unused_types(_: Option<ITfDocumentMgr>, _: Option<BSTR>, _: Option<PWSTR>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_factory_creates_tip_and_ex_and_key_sink() {
        unsafe {
            let mut factory_ptr: *mut c_void = std::ptr::null_mut();
            let hr = DllGetClassObject(&CLSID_OROT_TSF, &IClassFactory::IID, &mut factory_ptr);
            assert!(hr.is_ok(), "DllGetClassObject failed: {hr:?}");
            let factory = IClassFactory::from_raw(factory_ptr);

            // Windows TSF가 실제로 요청하는 IID_ITfTextInputProcessor 검증
            let tip: ITfTextInputProcessor = factory
                .CreateInstance(None)
                .expect("CreateInstance(ITfTextInputProcessor) must succeed");

            // ITfTextInputProcessorEx / ITfKeyEventSink QI 검증
            let _tip_ex: ITfTextInputProcessorEx = tip.cast().expect("QI ITfTextInputProcessorEx");
            let _sink: ITfKeyEventSink = tip.cast().expect("QI ITfKeyEventSink");
        }
    }
}
