//! Windows TSF 실제 활성화 E2E 검증기 (`windows-latest` CI에서 `regsvr32` 직후 실행).

#[cfg(windows)]
fn main() {
    use orot_tsf::tsf_com::{CLSID_OROT_TSF, GUID_OROT_PROFILE_KO};
    use windows::core::Interface;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::core::VARIANT;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{SetKeyboardState, HKL, VK_CONTROL, VK_LWIN, VK_RWIN};
    use windows::Win32::UI::TextServices::{
        CLSID_TF_InputProcessorProfiles, CLSID_TF_ThreadMgr, ITfInputProcessorProfileMgr,
        ITfCompartmentMgr, ITfKeyEventSink, ITfTextInputProcessor, ITfThreadMgr,
        GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_DISABLED,
        GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION, GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
        TF_IPPMF_FORSESSION, TF_POPF_ALL, TF_PROFILETYPE_INPUTPROCESSOR,
    };

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().expect("CoInitializeEx");

        // 1) 레지스트리 경유 COM 활성화 검증
        let tip: ITfTextInputProcessor =
            CoCreateInstance(&CLSID_OROT_TSF, None, CLSCTX_INPROC_SERVER)
                .expect("CoCreateInstance(CLSID_OROT_TSF) via Registry FAILED");
        println!("1) Registry CoCreateInstance(CLSID_OROT_TSF) OK!");
        drop(tip);

        // 2) 실제 TSF ThreadMgr + ActivateProfile (Win+Space로 오롯 선택하는 것과 동일)
        let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)
            .expect("CLSID_TF_ThreadMgr");
        let tid = tm.Activate().expect("tm.Activate");

        let mgr: ITfInputProcessorProfileMgr =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
                .expect("CLSID_TF_InputProcessorProfiles");
        mgr.ActivateProfile(
            TF_PROFILETYPE_INPUTPROCESSOR,
            0x0412,
            &CLSID_OROT_TSF,
            &GUID_OROT_PROFILE_KO,
            HKL::default(),
            TF_IPPMF_FORSESSION,
        )
        .expect("ActivateProfile(Orot) FAILED");
        println!("2) ActivateProfile(Orot) OK!");

        // 터미널은 이 값으로 입력기가 열려 있고 한글 모드인지 판단한다
        for (id, what) in [
            (GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, "open"),
            (GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION, "native"),
        ] {
            let mgr: ITfCompartmentMgr = tm.cast().expect("ITfCompartmentMgr");
            let value = mgr.GetCompartment(&id).and_then(|c| c.GetValue()).expect(what);
            assert_eq!(i32::try_from(&value).ok(), Some(1), "compartment {what}");
        }
        println!("compartments OK!");

        // 글자 키를 가져가야 할 때와 앱에 넘겨야 할 때 (Win+X 메뉴의 I 같은 것)
        {
            let dm = tm.CreateDocumentMgr().expect("CreateDocumentMgr");
            let (mut ctx, mut ec) = (None, 0);
            dm.CreateContext(tid, 0, None, &mut ctx, &mut ec).expect("CreateContext");
            let ctx = ctx.expect("context");
            dm.Push(&ctx).expect("Push");
            // CI의 콘솔에는 키보드 포커스가 없어 TSF가 키를 전달하지 않으므로 입력기를 직접 부른다
            let keys: ITfKeyEventSink = CoCreateInstance::<_, ITfTextInputProcessor>(&CLSID_OROT_TSF, None, CLSCTX_INPROC_SERVER)
                .and_then(|t| t.cast())
                .expect("ITfKeyEventSink");
            let eats_i = || keys.OnTestKeyDown(&ctx, WPARAM(0x49), LPARAM(0x17 << 16 | 1)).expect("OnTestKeyDown").as_bool();
            println!("context status: {:?}", ctx.GetStatus().map(|s| (s.dwDynamicFlags, s.dwStaticFlags)));
            assert!(eats_i(), "보통 입력칸에서는 I를 가져간다");
            for vk in [VK_LWIN, VK_RWIN, VK_CONTROL] {
                let mut state = [0u8; 256];
                state[vk.0 as usize] = 0x80;
                SetKeyboardState(&state).expect("SetKeyboardState");
                assert!(!eats_i(), "{vk:?}와 함께 누른 I는 앱의 단축키다");
            }
            SetKeyboardState(&[0; 256]).expect("SetKeyboardState");
            for id in [GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_COMPARTMENT_EMPTYCONTEXT] {
                let c = ctx.cast::<ITfCompartmentMgr>().and_then(|m| m.GetCompartment(&id)).expect("compartment");
                c.SetValue(tid, &VARIANT::from(1i32)).expect("SetValue");
                assert!(!eats_i(), "입력기를 끈 곳에서는 가져가지 않는다");
                c.SetValue(tid, &VARIANT::from(0i32)).expect("SetValue");
            }
            assert!(eats_i(), "다시 켜면 가져간다");
            println!("keys OK!");
            dm.Pop(TF_POPF_ALL).expect("Pop");
        } // COM을 닫기 전에 모두 놓는다

        // 3) %TEMP%\orot_tsf.log 확인
        if let Ok(tmp) = std::env::var("TEMP") {
            let p = std::path::PathBuf::from(tmp).join("orot_tsf.log");
            match std::fs::read_to_string(&p) {
                Ok(s) => println!("3) orot_tsf.log:\n{s}"),
                Err(e) => panic!("3) orot_tsf.log NOT FOUND at {}: {e}", p.display()),
            }
        }

        let _ = tm.Deactivate();
        CoUninitialize();
    }
}

#[cfg(not(windows))]
fn main() {
    println!("win_tsf_e2e is Windows-only");
}
