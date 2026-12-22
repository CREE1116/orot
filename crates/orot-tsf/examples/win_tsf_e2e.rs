//! Windows TSF 실제 활성화 E2E 검증기 (`windows-latest` CI에서 `regsvr32` 직후 실행).

#[cfg(windows)]
fn main() {
    use orot_tsf::tsf_com::{CLSID_OROT_TSF, GUID_OROT_PROFILE_KO};
    use windows::core::Interface;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
    use windows::Win32::UI::TextServices::{
        CLSID_TF_InputProcessorProfiles, CLSID_TF_ThreadMgr, ITfInputProcessorProfileMgr,
        ITfCompartmentMgr, ITfTextInputProcessor, ITfThreadMgr,
        GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION, GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
        TF_IPPMF_FORSESSION, TF_PROFILETYPE_INPUTPROCESSOR,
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
        let _tid = tm.Activate().expect("tm.Activate");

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
