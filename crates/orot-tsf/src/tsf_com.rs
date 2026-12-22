//! Windows Text Services Framework (TSF) COM DLL 실구현 (`#[cfg(windows)]`).
//!
//! 구성:
//!   - `OrotTextService`: `ITfTextInputProcessor`, `ITfKeyEventSink`, `ITfCompositionSink`
//!   - `OrotEditSession`: `ITfEditSession` (인라인 `ITfComposition` 갱신/확정)
//!   - `OrotClassFactory`: `IClassFactory`
//!   - `DllGetClassObject` / `DllCanUnloadNow` / `DllRegisterServer` / `DllUnregisterServer`
//!
//! 모든 키 이벤트는 `keymap::map_windows_key`로 변환 후 Named Pipe(`\\.\pipe\orot-ime-v6`)를 통해
//! 사용자당 1개만 떠 있는 `orot-daemon.exe`의 `V6Decoder`로 전달된다.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use orot_core::{EngineOutput, KeyEvent, Mode, OrotEngine};
use windows::core::{implement, w, Interface, BSTR, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_INVALIDARG, HMODULE, LPARAM, MAX_PATH, S_FALSE,
    S_OK, WPARAM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IClassFactory, IClassFactory_Impl, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ToUnicode, VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT,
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
};

use crate::keymap::map_windows_key;
use crate::protocol::{decode_output, encode_request, Request, PIPE_NAME};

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
static NEXT_SESSION_ID: AtomicU32 = AtomicU32::new(1);
static LAST_RESPAWN_MS: AtomicU64 = AtomicU64::new(0);

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PIPE_BUSY: i32 = 231;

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
    let daemon_exe = dir.join("orot-daemon.exe");
    if daemon_exe.exists() {
        let _ = Command::new(daemon_exe)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

/// Named Pipe(`\\.\pipe\orot-ime-v6`)로 데몬에 요청 1건을 보내고 응답을 받는다.
/// - `ERROR_PIPE_BUSY`: `WaitNamedPipeW`로 최대 2회 짧게 대기 후 재시도 (상태 찢어짐 방지)
/// - `ERROR_FILE_NOT_FOUND`: 데몬 사망 시 백그라운드 자동 재시작 트리거 후 폴백 반환
fn send_to_daemon(req: &Request) -> Option<EngineOutput> {
    let mut pipe = None;
    for attempt in 0..3 {
        match OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
            Ok(f) => {
                pipe = Some(f);
                break;
            }
            Err(e) => match e.raw_os_error() {
                Some(ERROR_PIPE_BUSY) if attempt < 2 => {
                    let wide: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
                    unsafe {
                        let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), 80);
                    }
                }
                Some(ERROR_FILE_NOT_FOUND) => {
                    maybe_respawn_daemon();
                    return None;
                }
                _ => return None,
            },
        }
    }
    let mut pipe = pipe?;
    let wire = encode_request(req);
    pipe.write_all(wire.as_bytes()).ok()?;
    pipe.flush().ok()?;
    let mut reader = BufReader::new(pipe);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    decode_output(&line)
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
        unsafe {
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
                    let _ = self.context.SetSelection(ec, &[sel.clone()]);
                    std::mem::ManuallyDrop::drop(&mut sel.range);
                    let _ = c.EndComposition(ec);
                    comp = None;
                } else if let Ok(ias) = self.context.cast::<ITfInsertAtSelection>() {
                    let _ = ias.InsertTextAtSelection(
                        ec,
                        windows::Win32::UI::TextServices::INSERT_TEXT_AT_SELECTION_FLAGS(0),
                        &wide,
                    );
                }
            }

            // 2) preedit 갱신 또는 종료
            if !self.output.preedit.is_empty() {
                let wide: Vec<u16> = self.output.preedit.encode_utf16().collect();
                let active_comp = if let Some(c) = comp.take() {
                    c
                } else {
                    let cc: ITfContextComposition = self.context.cast()?;
                    let ias: ITfInsertAtSelection = self.context.cast()?;
                    let range: ITfRange = ias.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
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
                let _ = self.context.SetSelection(ec, &[sel.clone()]);
                std::mem::ManuallyDrop::drop(&mut sel.range);
                *self.composition.borrow_mut() = Some(active_comp);
            } else if let Some(c) = comp.take() {
                let range = c.GetRange()?;
                let _ = range.SetText(ec, 0, &[]);
                let _ = c.EndComposition(ec);
            }
        }
        Ok(())
    }
}

#[implement(ITfTextInputProcessor, ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink)]
pub struct OrotTextService {
    session_id: u32,
    client_id: Cell<u32>,
    is_korean: Cell<bool>,
    thread_mgr: RefCell<Option<ITfThreadMgr>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    /// 데몬 미연결 시에도 기본 두벌식 한글 입력이 끊기지 않도록 인프로세스 폴백 엔진 유지
    fallback_engine: RefCell<OrotEngine>,
    /// 직전 키가 폴백 엔진으로 처리되었는지 (데몬 복구 시 모드 재동기화용)
    using_fallback: Cell<bool>,
}

impl OrotTextService {
    fn new() -> Self {
        let pid = std::process::id();
        let seq = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            session_id: (pid << 12) ^ (seq & 0x0FFF),
            client_id: Cell::new(0),
            is_korean: Cell::new(true),
            thread_mgr: RefCell::new(None),
            composition: Rc::new(RefCell::new(None)),
            fallback_engine: RefCell::new(OrotEngine::new()),
            using_fallback: Cell::new(false),
        }
    }

    /// 조합 중이 아닐 때 비-알파벳 특수키(Enter/Tab/BS/ESC/방향키/Space/기호)는
    /// TSF가 가로채지 않고 Windows Terminal 등 TUI 앱으로 직접 통과시켜야 한다.
    fn should_handle_event(&self, event: &KeyEvent) -> bool {
        if self.composition.borrow().is_some() {
            return true;
        }
        matches!(
            event,
            KeyEvent::LangSwitch | KeyEvent::Letter(_) | KeyEvent::ForcedPunct(_)
        )
    }

    fn key_event_from_win(&self, wparam: WPARAM, lparam: LPARAM) -> Option<KeyEvent> {
        unsafe {
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
            if ctrl || alt {
                return None;
            }
            let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
            let caps = (GetKeyState(VK_CAPITAL.0 as i32) as u16 & 0x0001) != 0;
            let vk = (wparam.0 & 0xFFFF) as u16;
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
            map_windows_key(vk, lparam.0, shift, caps, self.is_korean.get(), translated)
        }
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
        Ok(())
    }

    fn Deactivate(&self) -> windows::core::Result<()> {
        if let Some(tm) = self.thread_mgr.borrow_mut().take() {
            unsafe {
                if let Ok(ks) = tm.cast::<ITfKeystrokeMgr>() {
                    let _ = ks.UnadviseKeyEventSink(self.client_id.get());
                }
            }
        }
        *self.composition.borrow_mut() = None;
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for OrotTextService_Impl {
    fn ActivateEx(
        &self,
        ptim: Option<&ITfThreadMgr>,
        tid: u32,
        _dwflags: u32,
    ) -> windows::core::Result<()> {
        self.Activate(ptim, tid)
    }
}

impl ITfKeyEventSink_Impl for OrotTextService_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> windows::core::Result<()> {
        if fforeground.0 == 0 && self.composition.borrow().is_some() {
            *self.composition.borrow_mut() = None;
            let _ = send_to_daemon(&Request::ForceCommit {
                session: self.session_id,
            });
            let _ = self.fallback_engine.borrow_mut().force_commit();
        }
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        _pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::core::Result<BOOL> {
        let Some(event) = self.key_event_from_win(wparam, lparam) else {
            return Ok(BOOL(0));
        };
        Ok(BOOL(if self.should_handle_event(&event) { 1 } else { 0 }))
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
        let Some(event) = self.key_event_from_win(wparam, lparam) else {
            return Ok(BOOL(0));
        };
        if !self.should_handle_event(&event) {
            return Ok(BOOL(0));
        }
        let cur_mode = if self.is_korean.get() {
            Mode::Korean
        } else {
            Mode::English
        };
        let out = if self.using_fallback.get() {
            // 데몬 복구 시도: 연결되면 현재 모드를 맞춘 뒤 데몬으로 복귀
            if send_to_daemon(&Request::SetMode {
                session: self.session_id,
                mode: cur_mode,
            })
            .is_some()
            {
                self.using_fallback.set(false);
                let _ = self.fallback_engine.borrow_mut().force_commit();
                send_to_daemon(&Request::Key {
                    session: self.session_id,
                    event,
                })
                .unwrap_or_else(|| {
                    self.using_fallback.set(true);
                    self.fallback_engine.borrow_mut().handle_key(event)
                })
            } else {
                self.fallback_engine.borrow_mut().handle_key(event)
            }
        } else if let Some(resp) = send_to_daemon(&Request::Key {
            session: self.session_id,
            event,
        }) {
            resp
        } else {
            self.using_fallback.set(true);
            let mut fb = self.fallback_engine.borrow_mut();
            let _ = fb.set_mode(cur_mode);
            fb.handle_key(event)
        };
        self.is_korean.set(out.mode == Mode::Korean);
        let consumed = out.consume_key;

        if out.commit.is_some() || !out.preedit.is_empty() || self.composition.borrow().is_some() {
            let sink: ITfCompositionSink = unsafe { self.cast()? };
            let session_obj = OrotEditSession {
                context: ctx.clone(),
                composition: Rc::clone(&self.composition),
                sink,
                output: out,
            };
            let es: ITfEditSession = session_obj.into();
            unsafe {
                let res = ctx.RequestEditSession(
                    self.client_id.get(),
                    &es,
                    TF_ES_SYNC | TF_ES_READWRITE,
                );
                if res.is_err() {
                    let res_async = ctx.RequestEditSession(
                        self.client_id.get(),
                        &es,
                        TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                    );
                    if res_async.is_err() {
                        diag_log(&format!("RequestEditSession err={:?}", res_async));
                    }
                }
            }
        }
        Ok(BOOL(if consumed { 1 } else { 0 }))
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
        *self.composition.borrow_mut() = None;
        let _ = send_to_daemon(&Request::ForceCommit {
            session: self.session_id,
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
    let desc: Vec<u16> = "오롯 (Orot)".encode_utf16().collect();
    if profiles
        .RegisterProfile(
            &CLSID_OROT_TSF,
            LANGID_KO_KR,
            &GUID_OROT_PROFILE_KO,
            &desc,
            &path_buf[..len],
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
