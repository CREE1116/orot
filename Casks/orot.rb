cask "orot" do
  version "0.6.10"
  sha256 "46d9d2bfd99addc657887a3a3d5a0035e7a0e2fb66aef0b9dfb45ef7aba1a6fd"

  url "https://github.com/CREE1116/orot/releases/download/v#{version}/OrotIM-#{version}-macos.dmg"
  name "오롯 (Orot)"
  desc "오타 교정과 자연스러운 한/영 전환을 지원하는 로컬 macOS 한국어 입력기"
  homepage "https://cree1116.github.io/orot/"

  auto_updates true

  input_method "OrotIM.app"

  postflight do
    target = "#{Dir.home}/Library/Input Methods/OrotIM.app"
    if File.exist?(target)
      system_command "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", target], must_succeed: false
      system_command "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
                     args: ["-f", target], must_succeed: false
      system_command "/usr/bin/swift",
                     args: ["-e", "import Carbon; _ = TISRegisterInputSource(URL(fileURLWithPath: \"#{target}\") as CFURL)"],
                     must_succeed: false
      system_command "/usr/bin/killall", args: ["TextInputMenuAgent"], must_succeed: false
    end
  end

  uninstall signal: ["TERM", "OrotIM"]

  caveats <<~EOS
    시스템 설정 → 키보드 → 입력 소스 → '+' → 한국어에서 '오롯'을 추가하세요.
    Caps Lock 전환 지연 없이 쓰려면 'Caps Lock 키로 ABC 입력 소스 전환'을 끄는 것이 좋습니다.

    새 모델(.orot)은 아래 경로에 덮어쓰면 재시작 없이 자동 적용됩니다:
      ~/Library/Application Support/orot/model.orot
  EOS
end
