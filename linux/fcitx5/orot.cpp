// 오롯 Fcitx5 애드온. 키를 orot-ffi 엔진에 넘기고 결과를 그대로 적용하는 얇은 셸이다.
#include "orot.h"

#include <algorithm>
#include <cctype>
#include <chrono>
#include <cstdlib>
#include <filesystem>
#include <memory>
#include <string>

#include <fcitx-config/configuration.h>
#include <fcitx-config/iniparser.h>
#include <fcitx-config/option.h>
#include <fcitx-utils/i18n.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>

namespace {

using namespace fcitx;
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

constexpr auto kDoubleTap = 320ms;
constexpr auto kSaveInterval = 20s;
constexpr size_t kContextChars = 64;

FCITX_CONFIGURATION(
    OrotConfig,
    KeyListOption langSwitchKey{
        this,
        "LangSwitchKey",
        "한/영 전환 키",
        {Key(FcitxKey_Hangul), Key(FcitxKey_Alt_R)},
        KeyListConstrain({KeyConstrainFlag::AllowModifierLess,
                          KeyConstrainFlag::AllowModifierOnly})};
    Option<bool> manualMode{this, "ManualMode",
                            "수동 모드 (한/영 키 2연타로 전환)", false};
    Option<bool> autoSwitch{this, "AutoSwitch", "자동 한/영 전환", true};
    Option<bool> typoFix{this, "TypoFix", "두벌식 오타 교정", true};
    Option<bool> sebeolsik{this, "Sebeolsik", "세벌식 최종 자판", false};
    Option<bool> learnWords{this, "LearnWords",
                            "자주 쓰는 말 배우기 (이 컴퓨터에만 저장)", true};
    Option<bool> escToEnglish{this, "EscToEnglish", "ESC로 영문 전환", true};
    Option<bool> backtickInKorean{this, "BacktickInKorean",
                                  "한글 모드에서도 ` 입력", true};);

std::filesystem::path userDir() {
    const char *xdg = std::getenv("XDG_DATA_HOME");
    if (xdg && *xdg) {
        return std::filesystem::path(xdg) / "orot";
    }
    const char *home = std::getenv("HOME");
    return std::filesystem::path(home ? home : ".") / ".local/share/orot";
}

// 터미널에서는 어절마다 바로 확정하고 배우지 않는다. 비밀번호를 묻는 중인지 알 수 없다
// shortcut: 프로그램 이름을 주지 않는 Wayland 앱은 가려내지 못한다. 그런 터미널이 확인되면 늘린다
bool isTerminal(std::string program) {
    std::transform(program.begin(), program.end(), program.begin(),
                   [](unsigned char c) { return std::tolower(c); });
    for (const char *name : {"term", "konsole", "kitty", "alacritty", "ghostty", "tilix",
                             "ptyxis", "kgx", "foot", "guake", "yakuake", "warp"}) {
        if (program.find(name) != std::string::npos) {
            return true;
        }
    }
    return false;
}

class OrotEngine final : public InputMethodEngineV2 {
public:
    explicit OrotEngine(Instance *instance)
        : instance_(instance), personal_(userDir() / "personal.tsv") {
        // 사용자가 넣은 모델 → 설치된 모델 → 모델 없음 순서. 없어도 입력은 된다.
        const auto user = userDir() / "model.orot";
        if (orot_engine_reload_model(engine_.get(), user.c_str()) != 0 &&
            orot_engine_reload_model(engine_.get(), OROT_MODEL) != 0) {
            FCITX_WARN() << "Orot: no usable model, typing without it";
        }
        orot_engine_load_personal(engine_.get(), personal_.c_str());
        reloadConfig();
    }

    void keyEvent(const InputMethodEntry &, KeyEvent &event) override {
        auto *ic = event.inputContext();
        if (event.isRelease()) {
            return;
        }
        if (event.key().checkKeyList(*config_.langSwitchKey)) {
            switchLang(ic);
            event.filterAndAccept();
            return;
        }
        const Key key = event.rawKey();
        if (key.isModifier()) {
            return;
        }
        lastSwitch_ = {};
        if (ic->capabilityFlags().testAny(CapabilityFlag::PasswordOrSensitive)) {
            return;
        }
        if (key.states().testAny(KeyStates{KeyState::Ctrl, KeyState::Alt, KeyState::Super})) {
            // 단축키는 조합을 확정한 뒤 앱으로 보낸다
            press(ic, OROT_KEY_NAV_BOUNDARY);
            needsContext_ = true;
            return;
        }
        if (handle(ic, key)) {
            event.filterAndAccept();
        }
    }

    void activate(const InputMethodEntry &, InputContextEvent &event) override {
        needsContext_ = true;
        orot_engine_set_app_profile(engine_.get(), isTerminal(event.inputContext()->program())
                                                       ? OROT_PROFILE_TERMINAL
                                                       : OROT_PROFILE_NORMAL);
    }

    void deactivate(const InputMethodEntry &entry, InputContextEvent &event) override {
        // 포커스를 잃을 때는 앱이 조합 글자를 스스로 확정하므로, 입력기를 바꿀 때만 직접 확정한다
        if (event.type() == EventType::InputContextSwitchInputMethod) {
            apply(event.inputContext(), orot_engine_force_commit(engine_.get()));
        }
        reset(entry, event);
        if (Clock::now() - lastSave_ > kSaveInterval) {
            save();
        }
    }

    void reset(const InputMethodEntry &, InputContextEvent &event) override {
        orot_engine_abandon(engine_.get());
        lastSwitch_ = {};
        needsContext_ = true;
        showPreedit(event.inputContext(), "");
    }

    void save() override {
        lastSave_ = Clock::now();
        std::error_code ec;
        std::filesystem::create_directories(personal_.parent_path(), ec);
        orot_engine_save_personal(engine_.get(), personal_.c_str());
    }

    const Configuration *getConfig() const override { return &config_; }

    void setConfig(const RawConfig &raw) override {
        config_.load(raw, true);
        safeSaveAsIni(config_, "conf/orot.conf");
        applyConfig();
    }

    void reloadConfig() override {
        readAsIni(config_, "conf/orot.conf");
        applyConfig();
    }

    std::string subModeLabelImpl(const InputMethodEntry &, InputContext &) override {
        return modeLabel();
    }

    // 전환할 때 뜨는 알림에 "오롯 (한글)"처럼 붙는다
    std::string subMode(const InputMethodEntry &, InputContext &) override {
        return std::string(korean() ? "한글" : "영문") + (*config_.manualMode ? " · 수동" : "");
    }

private:
    struct FreeEngine {
        void operator()(OrotEngineHandle *h) const { orot_engine_free(h); }
    };

    bool korean() const { return orot_engine_get_mode(engine_.get()) == OROT_MODE_KOREAN; }
    std::string modeLabel() const { return korean() ? "한" : "A"; }

    void applyConfig() {
        const bool manual = *config_.manualMode;
        orot_engine_set_ml_options(engine_.get(), !manual && *config_.autoSwitch,
                                   !manual && *config_.typoFix, false);
        orot_engine_set_learning(engine_.get(), *config_.learnWords);
        orot_engine_set_layout(engine_.get(), *config_.sebeolsik ? 1 : 0);
        orot_engine_set_esc_to_english(engine_.get(), *config_.escToEnglish);
    }

    bool press(InputContext *ic, uint8_t kind, uint32_t ch = 0, bool shift = false) {
        return apply(ic, orot_engine_handle_key(engine_.get(), kind, ch, shift));
    }

    void switchLang(InputContext *ic) {
        const auto now = Clock::now();
        const bool doubleTap = now - lastSwitch_ <= kDoubleTap;
        lastSwitch_ = doubleTap ? Clock::time_point{} : now;
        press(ic, OROT_KEY_LANG_SWITCH);
        if (doubleTap) {
            config_.manualMode.setValue(!*config_.manualMode);
            safeSaveAsIni(config_, "conf/orot.conf");
            applyConfig();
        }
        instance_->showInputMethodInformation(ic);
    }

    bool handle(InputContext *ic, const Key &key) {
        const auto sym = key.sym();
        const bool shift = key.states().test(KeyState::Shift);
        // Key::isLAZ·isUAZ는 Shift나 NumLock이 켜져 있으면 거짓이다
        if ((sym >= FcitxKey_a && sym <= FcitxKey_z) || (sym >= FcitxKey_A && sym <= FcitxKey_Z)) {
            if (preedit_.empty() && needsContext_) {
                needsContext_ = false;
                syncContext(ic);
            }
            const uint32_t lower = Key::keySymToUnicode(sym) | 0x20;
            return press(ic, OROT_KEY_LETTER, lower,
                         shift || (key.states().test(KeyState::CapsLock) &&
                                  !(*config_.sebeolsik && korean())));
        }
        if (*config_.backtickInKorean && korean() &&
            (sym == FcitxKey_grave || sym == FcitxKey_asciitilde)) {
            return press(ic, OROT_KEY_FORCED_PUNCT, sym == FcitxKey_grave ? '`' : '~');
        }
        switch (sym) {
        case FcitxKey_space:
            return press(ic, OROT_KEY_SPACE);
        case FcitxKey_Return:
        case FcitxKey_KP_Enter:
            return press(ic, OROT_KEY_ENTER);
        case FcitxKey_BackSpace:
            return press(ic, OROT_KEY_BACKSPACE);
        case FcitxKey_Escape:
            return press(ic, OROT_KEY_ESCAPE);
        case FcitxKey_Tab:
        case FcitxKey_ISO_Left_Tab:
            // 확정이 키보다 먼저 전달되므로 Tab은 앱으로 보낸다 (macOS만 재전송이 필요하다)
            press(ic, OROT_KEY_TAB);
            return false;
        default:
            break;
        }
        const uint32_t ch = Key::keySymToUnicode(sym);
        if (ch >= 0x21 && ch != 0x7f) {
            // 숫자 키패드는 세벌식에서도 숫자다
            const bool pad = *config_.sebeolsik && key.isKeyPad();
            return press(ic, pad ? OROT_KEY_FORCED_PUNCT : OROT_KEY_PUNCT, ch);
        }
        needsContext_ = true;
        return press(ic, OROT_KEY_NAV_BOUNDARY);
    }

    void syncContext(InputContext *ic) {
        const auto &around = ic->surroundingText();
        if (!ic->capabilityFlags().test(CapabilityFlag::SurroundingText) || !around.isValid()) {
            return;
        }
        const auto &text = around.text();
        const size_t end = std::min(around.cursor(), around.anchor());
        const size_t begin = end > kContextChars ? end - kContextChars : 0;
        const auto from = utf8::nextNChar(text.begin(), begin);
        const std::string before(from, utf8::nextNChar(from, end - begin));
        if (!before.empty()) {
            orot_engine_sync_context(engine_.get(), before.c_str());
        }
    }

    bool apply(InputContext *ic, OrotResult result) {
        if (result.commit && *result.commit) {
            ic->commitString(result.commit);
        }
        showPreedit(ic, result.preedit ? result.preedit : "");
        const bool consumed = result.consume_key;
        orot_result_free(result);
        if (korean() != shownKorean_) {
            shownKorean_ = korean();
            ic->updateUserInterface(UserInterfaceComponent::StatusArea);
        }
        return consumed;
    }

    void showPreedit(InputContext *ic, const std::string &text) {
        if (text == preedit_) {
            return;
        }
        preedit_ = text;
        Text shown;
        if (!text.empty()) {
            shown.append(text, TextFormatFlag::Underline);
            shown.setCursor(static_cast<int>(text.size()));
        }
        auto &panel = ic->inputPanel();
        if (ic->capabilityFlags().test(CapabilityFlag::Preedit)) {
            panel.setClientPreedit(shown);
        } else {
            panel.setPreedit(shown);
        }
        ic->updatePreedit();
        ic->updateUserInterface(UserInterfaceComponent::InputPanel);
    }

    Instance *instance_;
    std::unique_ptr<OrotEngineHandle, FreeEngine> engine_{orot_engine_new()};
    std::filesystem::path personal_;
    OrotConfig config_;
    // 포커스는 한 번에 한 곳이고 옮길 때마다 reset이 오므로 엔진과 조합 상태도 하나면 된다
    std::string preedit_;
    bool needsContext_ = true;
    bool shownKorean_ = true;
    Clock::time_point lastSwitch_{};
    Clock::time_point lastSave_{};
};

class OrotFactory final : public AddonFactory {
    AddonInstance *create(AddonManager *manager) override {
        return new OrotEngine(manager->instance());
    }
};

} // namespace

FCITX_ADDON_FACTORY(OrotFactory);
