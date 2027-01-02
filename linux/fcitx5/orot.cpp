// 오롯 Fcitx5 애드온. 키를 orot-ffi 엔진에 넘기고 결과를 그대로 적용하는 얇은 셸이다.
#include "orot.h"

#include <algorithm>
#include <cctype>
#include <chrono>
#include <cstdlib>
#include <filesystem>
#include <functional>
#include <memory>
#include <sstream>
#include <string>
#include <utility>

#include <fcitx-config/configuration.h>
#include <fcitx-config/iniparser.h>
#include <fcitx-config/option.h>
#include <fcitx-utils/i18n.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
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
constexpr size_t kMaxSelection = 200;

FCITX_CONFIGURATION(
    OrotConfig,
    KeyListOption langSwitchKey{
        this,
        "LangSwitchKey",
        "한/영 전환 키",
        {Key(FcitxKey_Hangul), Key(FcitxKey_Alt_R)},
        KeyListConstrain({KeyConstrainFlag::AllowModifierLess,
                          KeyConstrainFlag::AllowModifierOnly})};
    KeyListOption candidateKey{
        this,
        "CandidateKey",
        "한자·기호·이모지·한/영 다시 바꾸기 키",
        {Key(FcitxKey_Hangul_Hanja), Key(FcitxKey_F9)},
        KeyListConstrain({KeyConstrainFlag::AllowModifierLess})};
    Option<bool> manualMode{this, "ManualMode",
                            "수동 모드 (한/영 키 2연타로 전환)", false};
    Option<bool> autoSwitch{this, "AutoSwitch", "자동 한/영 전환", true};
    Option<bool> typoFix{this, "TypoFix", "두벌식 오타 교정", true};
    Option<bool> sebeolsik{this, "Sebeolsik", "한국어 자판을 세벌식 최종으로", false};
    Option<bool> sebeolsik390{this, "Sebeolsik390", "한국어 자판을 세벌식 390으로", false};
    Option<std::string> englishLayout{this, "EnglishLayout",
                                      "영문 자판 (qwerty / colemak / dvorak)", "qwerty"};
    Option<bool> japanese{this, "Japanese", "일본어 로마자 자동 변환 (ja.opack)", false};
    Option<bool> japaneseEnParticle{this, "JapaneseEnParticle",
                                    "영문 + 일본어 조사 (APIで / PRを)", true};
    Option<bool> chinese{this, "Chinese", "중국어 병음 자동 변환 (zh.opack)", false};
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

bool isElectron(std::string program) {
    std::transform(program.begin(), program.end(), program.begin(),
                   [](unsigned char c) { return std::tolower(c); });
    for (const char *name : {"code", "cursor", "chrome", "chromium", "brave", "msedge",
                             "slack", "discord", "obsidian", "notion", "electron",
                             "antigravity", "claude", "figma"}) {
        if (program.find(name) != std::string::npos) {
            return true;
        }
    }
    return false;
}

class Choice final : public CandidateWord {
public:
    Choice(Text label, std::function<void(InputContext *)> pick)
        : CandidateWord(std::move(label)), pick_(std::move(pick)) {}
    void select(InputContext *ic) const override {
        const auto pick = pick_; // 고르면 목록과 함께 이 객체도 사라진다
        pick(ic);
    }

private:
    std::function<void(InputContext *)> pick_;
};

class OrotEngine final : public InputMethodEngineV2 {
public:
    explicit OrotEngine(Instance *instance)
        : instance_(instance), personal_(userDir() / "personal.tsv") {
        // 사용자가 넣은 언어팩 → 설치된 언어팩 → 사용자 model.orot → 설치된 model.orot 순서.
        const auto userPacks = userDir() / "packs";
        const auto userModel = userDir() / "model.orot";
        const bool loaded =
            (std::filesystem::is_directory(userPacks) &&
             orot_engine_reload_model(engine_.get(), userPacks.c_str()) == 0) ||
            (std::filesystem::is_directory(OROT_PACKS) &&
             orot_engine_reload_model(engine_.get(), OROT_PACKS) == 0) ||
            orot_engine_reload_model(engine_.get(), userModel.c_str()) == 0 ||
            orot_engine_reload_model(engine_.get(), OROT_MODEL) == 0;
        if (!loaded) {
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
        if (!event.rawKey().isModifier() && choose(ic, event.rawKey())) {
            event.filterAndAccept();
            return;
        }
        if (event.key().checkKeyList(*config_.langSwitchKey)) {
            closeCandidates(ic);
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
        if (event.key().checkKeyList(*config_.candidateKey) && openCandidates(ic)) {
            event.filterAndAccept();
            return;
        }
        if (key.states().testAny(KeyStates{KeyState::Ctrl, KeyState::Alt, KeyState::Super})) {
            // 단축키는 조합 중일 때만 처리한다. 텍스트가 선택된 상태면 덮어쓰지 않고 엔진 상태만 비운다.
            if (!preedit_.empty()) {
                const auto &around = ic->surroundingText();
                const bool hasSelection = ic->capabilityFlags().test(CapabilityFlag::SurroundingText)
                                          && around.isValid() && around.anchor() != around.cursor();
                if (hasSelection) {
                    orot_engine_abandon(engine_.get());
                    showPreedit(ic, "");
                } else {
                    press(ic, OROT_KEY_NAV_BOUNDARY);
                }
            }
            needsContext_ = true;
            return;
        }
        if (handle(ic, key)) {
            event.filterAndAccept();
        }
    }

    void activate(const InputMethodEntry &, InputContextEvent &event) override {
        needsContext_ = true;
        const std::string prog = event.inputContext()->program();
        const uint8_t profile = isTerminal(prog)   ? OROT_PROFILE_TERMINAL
                              : isElectron(prog)   ? OROT_PROFILE_ELECTRON
                                                   : OROT_PROFILE_NORMAL;
        orot_engine_set_app_profile(engine_.get(), profile);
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
        closeCandidates(event.inputContext());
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
    bool isSebeolsik() const { return *config_.sebeolsik || *config_.sebeolsik390; }
    std::string modeLabel() const { return korean() ? "한" : "A"; }

    void applyConfig() {
        const bool manual = *config_.manualMode;
        orot_engine_set_ml_options(engine_.get(), !manual && *config_.autoSwitch,
                                   !manual && *config_.typoFix, false);
        orot_engine_set_learning(engine_.get(), *config_.learnWords);
        const uint8_t koLayout = *config_.sebeolsik390 ? 2 : (*config_.sebeolsik ? 1 : 0);
        orot_engine_set_layout(engine_.get(), koLayout);
        std::string en = *config_.englishLayout;
        std::transform(en.begin(), en.end(), en.begin(),
                       [](unsigned char c) { return std::tolower(c); });
        const uint8_t enLayout = (en == "colemak") ? 1 : (en == "dvorak" ? 2 : 0);
        orot_engine_set_en_layout(engine_.get(), enLayout);
        orot_engine_set_ja_options(engine_.get(), *config_.japanese,
                                   !manual && *config_.autoSwitch,
                                   !manual && *config_.japaneseEnParticle);
        orot_engine_set_zh_options(engine_.get(), *config_.chinese,
                                   !manual && *config_.autoSwitch);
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
                                  !(isSebeolsik() && korean())));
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
            const bool pad = isSebeolsik() && key.isKeyPad();
            return press(ic, pad ? OROT_KEY_FORCED_PUNCT : OROT_KEY_PUNCT, ch);
        }
        needsContext_ = true;
        return press(ic, OROT_KEY_NAV_BOUNDARY);
    }

    // 조합 중인 글자나 선택한 글자의 후보를 연다. 바꿀 것이 없으면 키를 앱에 넘긴다
    bool openCandidates(InputContext *ic) {
        const bool composing = !preedit_.empty();
        std::string source = preedit_;
        const auto &around = ic->surroundingText();
        if (!composing && ic->capabilityFlags().test(CapabilityFlag::SurroundingText) &&
            around.isValid()) {
            source = around.selectedText();
        }
        if (source.empty() || utf8::length(source) > kMaxSelection) {
            return false;
        }
        char *raw = orot_engine_candidates(engine_.get(), source.c_str());
        if (!raw) {
            return false;
        }
        std::istringstream rows(raw);
        orot_string_free(raw);
        auto list = std::make_unique<CommonCandidateList>();
        list->setPageSize(9);
        list->setSelectionKey(Key::keyListFromString("1 2 3 4 5 6 7 8 9"));
        list->setLayoutHint(CandidateLayoutHint::Vertical);
        list->setCursorPositionAfterPaging(CursorPositionAfterPaging::ResetToFirst);
        for (std::string row; std::getline(rows, row, '\x1e');) {
            const auto cut = row.find('\x1f');
            const std::string text = row.substr(0, cut);
            const std::string note = cut == std::string::npos ? "" : row.substr(cut + 1);
            list->append<Choice>(Text(note.empty() ? text : text + "  " + note),
                                 [this, text, composing](InputContext *ic) {
                                     closeCandidates(ic);
                                     ic->commitString(text);
                                     if (composing) {
                                         orot_engine_replace_composition(engine_.get(),
                                                                         text.c_str());
                                         showPreedit(ic, "");
                                         showMode(ic);
                                     }
                                 });
        }
        list->setGlobalCursorIndex(0);
        ic->inputPanel().setCandidateList(std::move(list));
        ic->updateUserInterface(UserInterfaceComponent::InputPanel);
        return true;
    }

    void closeCandidates(InputContext *ic) {
        if (ic->inputPanel().candidateList()) {
            ic->inputPanel().setCandidateList(nullptr);
            ic->updateUserInterface(UserInterfaceComponent::InputPanel);
        }
    }

    // 후보 목록의 키면 참. 다른 키면 목록을 닫고, 그 키는 평소대로 입력된다
    bool choose(InputContext *ic, const Key &key) {
        const auto list =
            std::dynamic_pointer_cast<CommonCandidateList>(ic->inputPanel().candidateList());
        if (!list) {
            return false;
        }
        if (!key.states().testAny(KeyStates{KeyState::Ctrl, KeyState::Alt, KeyState::Super})) {
            switch (const auto sym = key.sym()) {
            case FcitxKey_Down:
                list->nextCandidate();
                break;
            case FcitxKey_Up:
                list->prevCandidate();
                break;
            case FcitxKey_Right:
            case FcitxKey_Page_Down:
            case FcitxKey_Tab:
                if (list->hasNext()) {
                    list->next();
                }
                break;
            case FcitxKey_Left:
            case FcitxKey_Page_Up:
                if (list->hasPrev()) {
                    list->prev();
                }
                break;
            case FcitxKey_space:
            case FcitxKey_Return:
            case FcitxKey_KP_Enter:
                list->candidate(std::max(list->cursorIndex(), 0)).select(ic);
                return true;
            case FcitxKey_Escape:
                closeCandidates(ic);
                return true;
            default:
                if (sym >= FcitxKey_1 && sym <= FcitxKey_9) {
                    if (const int i = sym - FcitxKey_1; i < list->size()) {
                        list->candidate(i).select(ic);
                    }
                    return true;
                }
                closeCandidates(ic);
                return false;
            }
            ic->updateUserInterface(UserInterfaceComponent::InputPanel);
            return true;
        }
        closeCandidates(ic);
        return false;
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
        showMode(ic);
        return consumed;
    }

    void showMode(InputContext *ic) {
        if (korean() != shownKorean_) {
            shownKorean_ = korean();
            ic->updateUserInterface(UserInterfaceComponent::StatusArea);
        }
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
