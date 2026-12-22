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
use windows::core::{implement, w, Interface, BSTR, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_INVALIDARG, HMODULE, LPARAM, MAX_PATH, S_FALSE,
    S_OK, WPARAM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IClassFactory, IClassFactory_Impl, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ToUnicode, VK_CAPITAL, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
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
use crate::keymap::{is_modifier, map_windows_key, VK_HANGUL};
use crate::lang_bar::{Indicator, ModeButton};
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
}

#[implement(ITfEditSession)]
struct ProbeSession {
    context: ITfContext,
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

/// 빈 문자열. `&[]`의 포인터는 유효한 주소가 아니라서 받는 쪽이 읽으면 죽을 수 있다.
fn empty() -> &'static [u16] {
    static NUL: [u16; 1] = [0];
    &NUL[..0]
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
    output: EngineOutput,
}

impl ITfEditSession_Impl for OrotEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> windows::core::Result<()> {
        guarded(Err(E_FAIL.into()), || unsafe {
            let mut comp = self.composition.borrow_mut().take();

            // 1) 확정 문자열(commit)이 있으면 현재 composition 범위에 쓰고 종료
            if let Some(ref commit_str) = self.output.commit {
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
            if !self.output.preedit.is_empty() {
                let wide: Vec<u16> = self.output.preedit.encode_utf16().collect();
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
                let _ = end_range.Collapse(ec, windows::Win32::UI::TextServices::TF_ANCHOR_END);
                let mut sel = TF_SELECTION {
                    range: std::mem::ManuallyDrop::new(Some(end_range)),
                    style: TF_SELECTIONSTYLE {
                        ase: TF_AE_NONE,
                        fInterimChar: BOOL(0),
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

#[implement(ITfTextInputProcessor, ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink)]
pub struct OrotTextService {
    client_id: Cell<u32>,
    thread_mgr: RefCell<Option<ITfThreadMgr>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    client: Rc<RefCell<Client>>,
    indicator: Rc<Indicator>,
    button: RefCell<Option<ITfLangBarItemButton>>,
    /// 커서가 옮겨졌을 수 있어 다음 단어 전에 앞 문맥을 다시 읽어야 하는가
    needs_context: Cell<bool>,
    /// `OnTestKeyDown`에서 읽은 비밀번호 칸 여부. 바로 뒤따르는 `OnKeyDown`이 한 번만 쓴다.
    probed_password: Cell<Option<bool>>,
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
            needs_context: Cell::new(true),
            probed_password: Cell::new(None),
        }
    }

    fn is_composing(&self) -> bool {
        self.client.borrow_mut().engine().is_composing()
    }

    /// 조합을 버리고 앱 쪽 상태에 맞춘다 (글자는 앱에 이미 남아 있다).
    fn drop_composition(&self) {
        let old = self.composition.borrow_mut().take();
        drop(old);
        self.needs_context.set(true);
        if let Ok(mut c) = self.client.try_borrow_mut() {
            c.engine().abandon();
        }
    }

    /// 비밀번호 칸이면 true. 처음 조합할 때 커서 앞 문맥도 함께 읽어 둔다.
    fn probe(&self, ctx: &ITfContext) -> bool {
        if is_disabled(ctx) {
            return true;
        }
        let out = Rc::new(RefCell::new(Probe::default()));
        let session: ITfEditSession = ProbeSession {
            context: ctx.clone(),
            out: Rc::clone(&out),
        }
        .into();
        let _ = unsafe {
            ctx.RequestEditSession(self.client_id.get(), &session, TF_ES_SYNC | TF_ES_READ)
        };
        let probe = out.take();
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
            let caps_double = client.opts().caps_double;
            let korean = client.engine().mode() == Mode::Korean;
            map_windows_key(vk, lparam.0, shift, caps, korean, caps_double, translated)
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
        if self.is_manual_toggle(wparam) {
            return true;
        }
        let Some(event) = self.key_event_from_win(wparam, lparam) else {
            return false;
        };
        if self.is_composing() || event == KeyEvent::LangSwitch {
            return true;
        }
        if matches!(event, KeyEvent::Letter(_)) && self.client.borrow().passes_letters() {
            self.needs_context.set(true);
            return false;
        }
        if matches!(event, KeyEvent::Letter(_) | KeyEvent::ForcedPunct(_)) {
            let password = ctx.map_or(true, |c| self.probe(c)); // 입력칸이 없으면 앱에 넘긴다
            self.probed_password.set(Some(password));
            return !password;
        }
        // 조합 밖의 경계 키는 앱이 직접 받지만(터미널 호환), 엔진도 알아야 한다: ESC 영문 전환, 줄바꿈, `/`
        self.boundary_moved(event);
        let mode = self.client.borrow_mut().handle_key(event).mode;
        self.indicator.show(mode);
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
        if self.is_manual_toggle(wparam) {
            // 누르고 있을 때의 반복 입력은 무시한다
            if lparam.0 & (1 << 30) == 0 {
                self.client.borrow_mut().toggle_manual();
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
        self.indicator.show(out.mode);
        let consumed = out.consume_key;
        if out.commit.is_none() && out.preedit.is_empty() && self.composition.borrow().is_none() {
            return consumed;
        }
        let session: ITfEditSession = OrotEditSession {
            context: ctx.clone(),
            composition: Rc::clone(&self.composition),
            sink,
            output: out,
        }
        .into();
        // 바깥 Err = 요청 거절, 안쪽 Err = 편집 세션 실패
        let request = |flags| unsafe {
            ctx.RequestEditSession(self.client_id.get(), &session, flags)
                .and_then(|hr| hr.ok())
        };
        if request(TF_ES_SYNC | TF_ES_READWRITE).is_err() {
            if let Err(e) = request(TF_ES_ASYNCDONTCARE | TF_ES_READWRITE) {
                // 화면에 넣지 못한 글자를 삼키지 말고 키를 앱에 넘긴다
                diag_log(&format!("RequestEditSession err={e:?}"));
                self.drop_composition();
                return false;
            }
        }
        consumed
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
        guarded((), || self.client.borrow_mut().refresh_opts());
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

impl ITfKeyEventSink_Impl for OrotTextService_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> windows::core::Result<()> {
        guarded((), || {
            if self.is_composing() {
                self.drop_composition();
            }
            self.needs_context.set(true);
            if fforeground.as_bool() {
                self.client.borrow_mut().refresh_opts();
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
        guarded((), || self.drop_composition());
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
    let dll_path = &path_buf[..=len];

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
