//! 작업 표시줄의 가/A 표시 (Windows 8+는 `GUID_LBI_INPUTMODE` 항목만 보여 준다).

use crate::client::Client;
use crate::tsf_com::{guarded, CLSID_OROT_TSF};
use orot_core::{KeyEvent, Mode};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use windows::core::{implement, w, IUnknown, Interface, Owned, BSTR, GUID, VARIANT};
use windows::Win32::Foundation::{
    BOOL, COLORREF, E_FAIL, E_INVALIDARG, E_NOTIMPL, POINT, RECT,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DrawTextW, GdiFlush,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, FW_BOLD, TRANSPARENT,
};
use windows::Win32::System::Ole::{CONNECT_E_ADVISELIMIT, CONNECT_E_NOCONNECTION};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::TextServices::{
    ITfCompartment, ITfCompartmentMgr, ITfThreadMgr, GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, TF_CONVERSIONMODE_ALPHANUMERIC, TF_CONVERSIONMODE_NATIVE,
    ITfLangBarItem, ITfLangBarItemButton, ITfLangBarItemButton_Impl, ITfLangBarItemSink,
    ITfLangBarItem_Impl, ITfMenu, ITfSource, ITfSource_Impl, TfLBIClick, GUID_LBI_INPUTMODE,
    TF_LANGBARITEMINFO, TF_LBI_CLK_LEFT, TF_LBI_CLK_RIGHT, TF_LBI_ICON, TF_LBI_STYLE_BTN_BUTTON,
    TF_LBI_STYLE_SHOWNINTRAY, TF_LBI_TEXT, TF_LBI_TOOLTIP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateIconIndirect, GetSystemMetrics, ASFW_ANY, HICON, ICONINFO, SM_CXSMICON,
};

/// 표시 상태. 입력 서비스와 버튼이 함께 쓴다.
#[derive(Default)]
pub struct Indicator {
    english: Cell<bool>,
    manual: Cell<bool>,
    sink: RefCell<Option<ITfLangBarItemSink>>,
    /// 앱과 윈도우가 한/영 상태를 읽는 곳과 우리 클라이언트 ID
    conversion: RefCell<Option<(ITfCompartment, u32)>>,
}

impl Indicator {
    /// 입력기가 열려 있다고 알리고 한/영 상태를 공개한다. 터미널은 닫힌 입력기에 키를 주지 않는다.
    pub fn attach(&self, tm: &ITfThreadMgr, tid: u32) -> windows::core::Result<()> {
        unsafe {
            let mgr: ITfCompartmentMgr = tm.cast()?;
            mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?
                .SetValue(tid, &VARIANT::from(1i32))?;
            let conversion = mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION)?;
            *self.conversion.borrow_mut() = Some((conversion, tid));
        }
        self.publish_mode();
        Ok(())
    }

    pub fn detach(&self) {
        let old = self.conversion.borrow_mut().take();
        drop(old);
    }

    fn publish_mode(&self) {
        let conversion = self.conversion.borrow().clone();
        if let Some((c, tid)) = conversion {
            let mode = if self.english.get() {
                TF_CONVERSIONMODE_ALPHANUMERIC
            } else {
                TF_CONVERSIONMODE_NATIVE
            };
            let _ = unsafe { c.SetValue(tid, &VARIANT::from(mode as i32)) };
        }
    }

    pub fn show(&self, (mode, manual): (Mode, bool)) {
        let english = mode == Mode::English;
        let switched = self.english.replace(english) != english;
        if switched {
            self.publish_mode();
        }
        if self.manual.replace(manual) != manual || switched {
            let sink = self.sink.borrow().clone();
            if let Some(s) = sink {
                let _ = unsafe { s.OnUpdate(TF_LBI_ICON | TF_LBI_TEXT | TF_LBI_TOOLTIP) };
            }
        }
    }

    fn label(&self) -> &'static str {
        if self.english.get() {
            "A"
        } else {
            "가"
        }
    }
}

#[implement(ITfLangBarItemButton, ITfLangBarItem, ITfSource)]
pub struct ModeButton {
    pub indicator: Rc<Indicator>,
    pub client: Rc<RefCell<Client>>,
}

impl ITfLangBarItem_Impl for ModeButton_Impl {
    fn GetInfo(&self, pinfo: *mut TF_LANGBARITEMINFO) -> windows::core::Result<()> {
        if pinfo.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut desc = [0u16; 32];
        for (d, s) in desc.iter_mut().zip("오롯 한/영".encode_utf16()) {
            *d = s;
        }
        unsafe {
            pinfo.write(TF_LANGBARITEMINFO {
                clsidService: CLSID_OROT_TSF,
                guidItem: GUID_LBI_INPUTMODE,
                dwStyle: TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY,
                ulSort: 0,
                szDescription: desc,
            });
        }
        Ok(())
    }

    fn GetStatus(&self) -> windows::core::Result<u32> {
        Ok(0)
    }

    fn Show(&self, _fshow: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetTooltipString(&self) -> windows::core::Result<BSTR> {
        let lang = if self.indicator.english.get() { "영문" } else { "한글" };
        let mode = if self.indicator.manual.get() { "수동" } else { "자동" };
        Ok(BSTR::from(format!("오롯: {lang} · {mode} (우클릭: 설정)")))
    }
}

impl ITfLangBarItemButton_Impl for ModeButton_Impl {
    fn OnClick(
        &self,
        click: TfLBIClick,
        _pt: &POINT,
        _prcarea: *const RECT,
    ) -> windows::core::Result<()> {
        if click == TF_LBI_CLK_LEFT {
            guarded((), || {
                // 조합 중이면 편집 세션이 필요하므로 건드리지 않는다
                let shown = self.client.try_borrow_mut().ok().and_then(|mut c| {
                    (!c.engine().is_composing()).then(|| {
                        c.handle_key(KeyEvent::LangSwitch);
                        c.shown()
                    })
                });
                if let Some(shown) = shown {
                    self.indicator.show(shown);
                }
            });
        } else if click == TF_LBI_CLK_RIGHT {
            guarded((), || {
                // 데몬이 띄운 메뉴가 앞으로 나올 수 있게 전경 권한을 넘긴다
                let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
                if let Ok(mut c) = self.client.try_borrow_mut() {
                    c.open_menu();
                }
            });
        }
        Ok(())
    }

    fn InitMenu(&self, _pmenu: Option<&ITfMenu>) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnMenuSelect(&self, _wid: u32) -> windows::core::Result<()> {
        Ok(())
    }

    fn GetIcon(&self) -> windows::core::Result<HICON> {
        guarded(Err(E_FAIL.into()), || unsafe {
            draw_icon(self.indicator.label(), self.indicator.manual.get())
        })
    }

    fn GetText(&self) -> windows::core::Result<BSTR> {
        Ok(BSTR::from(self.indicator.label()))
    }
}

impl ITfSource_Impl for ModeButton_Impl {
    fn AdviseSink(
        &self,
        riid: *const GUID,
        punk: Option<&IUnknown>,
    ) -> windows::core::Result<u32> {
        let (false, Some(punk)) = (riid.is_null(), punk) else {
            return Err(E_INVALIDARG.into());
        };
        if unsafe { *riid } != ITfLangBarItemSink::IID {
            return Err(E_INVALIDARG.into());
        }
        let mut slot = self.indicator.sink.borrow_mut();
        if slot.is_some() {
            return Err(CONNECT_E_ADVISELIMIT.into());
        }
        *slot = Some(punk.cast()?);
        Ok(1)
    }

    fn UnadviseSink(&self, _dwcookie: u32) -> windows::core::Result<()> {
        let old = self.indicator.sink.borrow_mut().take();
        old.map(drop).ok_or_else(|| CONNECT_E_NOCONNECTION.into())
    }
}

fn taskbar_is_light() -> bool {
    let (mut v, mut len) = (0u32, 4u32);
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut c_void),
            Some(&mut len),
        );
    }
    v == 1
}

/// 글자 하나를 32비트 알파 아이콘으로 그린다. 수동 모드에서는 맥처럼 흐리다. 받은 쪽(TSF)이 아이콘을 해제한다.
unsafe fn draw_icon(label: &str, faint: bool) -> windows::core::Result<HICON> {
    let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let color = Owned::new(CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?);
    let mask = Owned::new(CreateBitmap(size, size, 1, 1, None));
    let font = Owned::new(CreateFontW(
        size, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, 1, 0, 0, 4, 0, w!("Malgun Gothic"),
    ));
    let dc = CreateCompatibleDC(None);
    let old_bmp = SelectObject(dc, *color);
    let old_font = SelectObject(dc, *font);
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, COLORREF(0x00FF_FFFF));
    let mut text: Vec<u16> = label.encode_utf16().collect();
    let mut rect = RECT {
        right: size,
        bottom: size,
        ..Default::default()
    };
    DrawTextW(dc, &mut text, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    let _ = GdiFlush();
    SelectObject(dc, old_font);
    SelectObject(dc, old_bmp);
    let _ = DeleteDC(dc);

    // 검은 바탕의 흰 글자 밝기를 알파로 쓴다 (색은 알파를 미리 곱한 값)
    let light = taskbar_is_light();
    for px in std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize) {
        let a = ((*px >> 8) & 0xFF) * if faint { 45 } else { 100 } / 100;
        *px = if light { a << 24 } else { a * 0x0101_0101 };
    }
    CreateIconIndirect(&ICONINFO {
        fIcon: BOOL(1),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: *mask,
        hbmColor: *color,
    })
}
