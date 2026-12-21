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
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use orot_core::{EngineOutput, KeyEvent, OrotEngine};
use windows::core::{implement, w, Interface, BSTR, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_INVALIDARG, HMODULE, LPARAM, MAX_PATH, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, IClassFactory, IClassFactory_Impl, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ToUnicode, VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT, GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT, GUID_TFCAT_TIPCAP_UIELEMENTENABLED, GUID_TFCAT_TIP_KEYBOARD,
    ITfCategoryMgr, ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
    ITfContextComposition, ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl,
    ITfInputProcessorProfileMgr, ITfInputProcessorProfiles, ITfInsertAtSelection, ITfKeyEventSink,
    ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfRange, ITfTextInputProcessor,
    ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl, ITfTextInputProcessor_Impl,
    ITfThreadMgr, TF_AE_NONE, TF_ES_ASYNCDONTCARE, TF_ES_READWRITE, TF_IAS_QUERYONLY,
    TF_SELECTION, TF_SELECTIONSTYLE, TF_ST_CORRECTION,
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

/// Named Pipe(`\\.\pipe\orot-ime-v6`)로 데몬에 요청 1건을 보내고 응답을 받는다.
/// 데몬이 꺼져 있으면 fail-open(None)으로 앱에 키를 그대로 통과시킨다.
fn send_to_daemon(req: &Request) -> Option<EngineOutput> {
    let mut pipe = OpenOptions::new().read(true).write(true).open(PIPE_NAME).ok()?;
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
                    range.SetText(ec, TF_ST_CORRECTION, &wide)?;
                    let _ = range.Collapse(ec, windows::Win32::UI::TextServices::TF_ANCHOR_END);
                    let sel = TF_SELECTION {
                        range: std::mem::ManuallyDrop::new(Some(range)),
                        style: TF_SELECTIONSTYLE {
                            ase: TF_AE_NONE,
                            fInterimChar: BOOL(0),
                        },
                    };
                    let _ = self.context.SetSelection(ec, &[sel]);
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
                range.SetText(ec, TF_ST_CORRECTION, &wide)?;
                let end_range = range.Clone()?;
                let _ = end_range.Collapse(ec, windows::Win32::UI::TextServices::TF_ANCHOR_END);
                let sel = TF_SELECTION {
                    range: std::mem::ManuallyDrop::new(Some(end_range)),
                    style: TF_SELECTIONSTYLE {
                        ase: TF_AE_NONE,
                        fInterimChar: BOOL(0),
                    },
                };
                let _ = self.context.SetSelection(ec, &[sel]);
                *self.composition.borrow_mut() = Some(active_comp);
            } else if let Some(c) = comp.take() {
                let range = c.GetRange()?;
                let _ = range.SetText(ec, TF_ST_CORRECTION, &[]);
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
}

impl OrotTextService {
    fn new() -> Self {
        Self {
            session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            client_id: Cell::new(0),
            is_korean: Cell::new(true),
            thread_mgr: RefCell::new(None),
            composition: Rc::new(RefCell::new(None)),
            fallback_engine: RefCell::new(OrotEngine::new()),
        }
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
    fn OnSetFocus(&self, _fforeground: BOOL) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        _pic: Option<&ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::core::Result<BOOL> {
        let want = self.key_event_from_win(wparam, lparam).is_some();
        Ok(BOOL(if want { 1 } else { 0 }))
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
        let out = send_to_daemon(&Request::Key {
            session: self.session_id,
            event,
        })
        .unwrap_or_else(|| self.fallback_engine.borrow_mut().handle_key(event));
        self.is_korean.set(out.mode == orot_core::Mode::Korean);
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
                    TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
                );
                if res.is_err() {
                    diag_log(&format!("RequestEditSession err={:?}", res));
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

    #[test]
    fn e2e_tsf_activate_and_type_hangul() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::TextServices::CLSID_TF_ThreadMgr;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let tm: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)
                    .expect("CoCreateInstance(CLSID_TF_ThreadMgr)");
            let tid = tm.Activate().expect("tm.Activate()");

            let tip: ITfTextInputProcessor = OrotTextService::new().into();
            tip.Activate(&tm, tid).expect("OrotTextService::Activate");

            let doc_mgr = tm.CreateDocumentMgr().expect("CreateDocumentMgr");
            let mut ec_cookie = 0u32;
            let mut ctx_opt: Option<ITfContext> = None;
            doc_mgr
                .CreateContext(tid, 0, None, &mut ctx_opt, &mut ec_cookie)
                .expect("CreateContext");
            let ctx = ctx_opt.expect("ITfContext");
            doc_mgr.Push(&ctx).expect("Push context");

            let sink: ITfKeyEventSink = tip.cast().expect("cast ITfKeyEventSink");
            // 'd'(ㅇ, scancode 0x20), 'k'(ㅏ, scancode 0x25), 's'(ㄴ, scancode 0x1F) -> "안"
            for (vk, sc) in [(0x44usize, 0x20isize), (0x4Busize, 0x25isize), (0x53usize, 0x1Fisize)] {
                let want = sink
                    .OnTestKeyDown(&ctx, WPARAM(vk), LPARAM(sc << 16))
                    .expect("OnTestKeyDown");
                assert_eq!(want.0, 1, "OnTestKeyDown must want letter key vk={vk:#x}");
                let eaten = sink
                    .OnKeyDown(&ctx, WPARAM(vk), LPARAM(sc << 16))
                    .expect("OnKeyDown");
                assert_eq!(eaten.0, 1, "OnKeyDown must consume letter key vk={vk:#x}");
            }

            tip.Deactivate().expect("tip.Deactivate");
            let _ = tm.Deactivate();
            CoUninitialize();
        }
    }
}
