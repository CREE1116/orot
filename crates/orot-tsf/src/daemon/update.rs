//! GitHub 릴리즈에서 새 모델과 새 앱을 찾는다. 모델은 바로 갈아 끼우고, 앱은 사용자가 누르면 설치한다.

use crate::is_newer_version;

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    sha256: String,
}

/// 태그가 `prefix`로 시작하고 이름이 `suffix`로 끝나는 파일이 있는, `current`보다 새 릴리즈 중 최신.
fn newest(releases: &str, prefix: &str, suffix: &str, current: &str) -> Option<Release> {
    let mut best: Option<Release> = None;
    for chunk in releases.split("\"tag_name\"").skip(1) {
        let Some(tag) = chunk.split('"').nth(1) else { continue };
        let version = tag.trim_start_matches("model3-");
        let floor = best.as_ref().map_or(current, |b| &b.version);
        let pre = value(chunk, "prerelease").is_some_and(|v| v.trim_start().starts_with("true"));
        if !tag.starts_with(prefix) || pre || !is_newer_version(version, floor) {
            continue;
        }
        let mut rest = chunk;
        while let Some(after) = value(rest, "browser_download_url") {
            let asset = &rest[..rest.len() - after.len()];
            rest = after;
            let Some(url) = after.split('"').nth(1) else { break };
            if url.starts_with("https://") && url.ends_with(suffix) {
                // 한 파일의 정보에서 digest는 주소보다 앞에 온다
                let sha256 = asset.rsplit("\"sha256:").next().and_then(|d| d.get(..64)).unwrap_or("");
                best = Some(Release {
                    version: version.to_string(),
                    url: url.to_string(),
                    sha256: sha256.to_string(),
                });
                break;
            }
        }
    }
    best
}

/// `"key":` 바로 뒤
fn value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let key = format!("\"{key}\":");
    json.find(&key).map(|i| &json[i + key.len()..])
}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::{notify, settings_window, Daemon};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::{Arc, Mutex, MutexGuard};

    pub enum State {
        Idle,
        Checking,
        Latest,
        Available(Release),
        Installing,
        Failed(&'static str),
    }

    static STATE: Mutex<State> = Mutex::new(State::Idle);

    pub fn state() -> MutexGuard<'static, State> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(s: State) {
        *state() = s;
        settings_window::update_changed();
    }

    /// 설정 창의 업데이트 단추. 찾아 둔 새 버전이 있으면 설치하고, 없으면 확인한다.
    pub fn advance(daemon: &Arc<Daemon>) {
        let found = match &*state() {
            State::Checking | State::Installing => return,
            State::Available(r) => Some(r.clone()),
            _ => None,
        };
        let daemon = Arc::clone(daemon);
        set(if found.is_some() { State::Installing } else { State::Checking });
        std::thread::spawn(move || match found {
            Some(r) => {
                if let Err(why) = install(&r) {
                    set(State::Failed(why));
                }
            }
            None => check(&daemon),
        });
    }

    /// 로그인 직후 한 번 확인하고, 새 앱이 있으면 알린다.
    pub fn check_in_background(daemon: &Arc<Daemon>) {
        if !matches!(*state(), State::Idle) {
            return;
        }
        set(State::Checking);
        check(daemon);
        if let State::Available(r) = &*state() {
            notify(&format!("오롯 {} 업데이트", r.version), "누르면 설정 창에서 바로 설치할 수 있습니다.");
        }
    }

    fn check(daemon: &Daemon) {
        let Some(releases) = fetch() else {
            return set(State::Failed("업데이트를 확인하지 못했습니다"));
        };
        swap_model(daemon, &releases);
        set(match newest(&releases, "v", "-windows-x64-setup.exe", env!("CARGO_PKG_VERSION")) {
            Some(r) => State::Available(r),
            None => State::Latest,
        });
    }

    /// 콘솔 창을 띄우지 않고 실행한다. curl과 certutil은 윈도우 10부터 들어 있다.
    fn quiet(tool: &str) -> Command {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new(tool);
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }

    fn fetch() -> Option<String> {
        let out = quiet("curl.exe")
            .args(["-fsSL", "--max-time", "15", "-H", "Accept: application/vnd.github+json", "-H"])
            .arg(concat!("User-Agent: OrotDaemon/", env!("CARGO_PKG_VERSION")))
            .arg("https://api.github.com/repos/CREE1116/orot/releases?per_page=15")
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn download(url: &str, to: &Path, seconds: &str) -> bool {
        let ok = quiet("curl.exe")
            .args(["-fsSL", "--max-time", seconds, "-o"])
            .arg(to)
            .arg(url)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            let _ = std::fs::remove_file(to);
        }
        ok
    }

    /// 새 `model3-v*`(파일 형식 3)이 있으면 재시작 없이 갈아 끼운다.
    fn swap_model(daemon: &Daemon, releases: &str) {
        let current =
            daemon.advisor().model.as_ref().map(|m| m.version().to_string()).unwrap_or_default();
        let Some(r) = newest(releases, "model3-v", ".orot", &current) else { return };
        let Some(dir) = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Orot")) else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join(".model.orot.tmp");
        if !download(&r.url, &tmp, "60") {
            return;
        }
        // 먼저 갈아 끼워야 기존 model.orot의 파일 매핑이 풀려 덮어쓸 수 있다
        if daemon.advisor().reload(&tmp).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        let _ = std::fs::rename(&tmp, dir.join("model.orot"));
    }

    /// 설치 파일을 받아 확인하고 실행한다. 설치 프로그램이 이 데몬을 끝내고 새 데몬을 띄운다.
    fn install(r: &Release) -> Result<(), &'static str> {
        use windows::core::{w, HSTRING, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let setup = std::env::temp_dir().join("OrotIM-setup.exe");
        if !download(&r.url, &setup, "300") {
            return Err("내려받지 못했습니다");
        }
        let hash = quiet("certutil.exe").arg("-hashfile").arg(&setup).arg("SHA256").output();
        let same = hash.is_ok_and(|o| {
            r.sha256.len() == 64 && String::from_utf8_lossy(&o.stdout).to_lowercase().contains(&r.sha256)
        });
        if !same {
            let _ = std::fs::remove_file(&setup);
            return Err("내려받은 파일이 릴리즈와 다릅니다");
        }
        let file = HSTRING::from(setup.as_os_str());
        let h = unsafe {
            ShellExecuteW(None, w!("open"), &file, w!("/SILENT"), PCWSTR::null(), SW_SHOWNORMAL)
        };
        // 32 이하는 실패. 관리자 권한 창에서 '아니요'를 눌러도 여기로 온다
        if h.0 as isize > 32 { Ok(()) } else { Err("설치를 시작하지 못했습니다") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_newest_app_and_model() {
        let asset = |name: &str, sha: char| {
            format!(
                r#"{{"name":"{name}","digest":"sha256:{}","browser_download_url":"https://x/{name}"}}"#,
                sha.to_string().repeat(64)
            )
        };
        let release = |tag: &str, pre: bool, assets: &[String]| {
            format!(
                r#"{{"tag_name":"{tag}","prerelease":{pre},"assets":[{}],"body":"\"browser_download_url\":\"https://evil/x-windows-x64-setup.exe\""}}"#,
                assets.join(",")
            )
        };
        let (dmg, exe) = (asset("O-macos.dmg", 'a'), asset("O-windows-x64-setup.exe", 'b'));
        let json = format!(
            "[{}]",
            [
                release("v0.9.0", true, &[exe.clone()]),
                release("v0.8.0", false, &[dmg.clone()]),
                release("model3-v16.2", false, &[asset("model.orot", 'c')]),
                release("v0.6.5", false, &[dmg.clone(), exe.clone()]),
                release("v0.7.0", false, &[dmg, exe]),
                release("model-v17.0", false, &[asset("model.orot", 'd')]),
            ]
            .join(",")
        );
        let app = |cur| newest(&json, "v", "-windows-x64-setup.exe", cur);
        // 시험판과 윈도우 파일이 없는 릴리즈는 건너뛴다
        let r = app("0.6.4").unwrap();
        assert_eq!((r.version.as_str(), r.sha256), ("v0.7.0", "b".repeat(64)));
        assert_eq!(r.url, "https://x/O-windows-x64-setup.exe");
        assert_eq!(app("0.7.0"), None);
        let model = newest(&json, "model3-v", ".orot", "v16").unwrap();
        assert_eq!((model.version.as_str(), model.sha256), ("v16.2", "c".repeat(64)));
        assert_eq!(newest("{\"message\":\"rate limit\"}", "v", ".exe", "0"), None);
    }
}
