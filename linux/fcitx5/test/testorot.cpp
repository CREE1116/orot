// 실제 Fcitx5 인스턴스에 키를 넣고, 앱이 받는 확정 글자를 확인한다.
#include <chrono>
#include <cstdlib>
#include <string>
#include <thread>

#include <fcitx-utils/eventdispatcher.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/testing.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodmanager.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <testfrontend_public.h>

using namespace fcitx;

static void run(Instance *instance, bool model) {
    auto &imm = instance->inputMethodManager();
    auto group = imm.currentGroup();
    group.inputMethodList().clear();
    // 둘 이상 등록하면 Fcitx5가 한/영 키를 가로채 입력기를 바꾼다 (README의 권장 구성은 오롯 하나)
    group.inputMethodList().push_back(InputMethodGroupItem("orot"));
    group.setDefaultInputMethod("");
    imm.setGroup(group);

    auto *front = instance->addonManager().addon("testfrontend");
    const auto uuid = front->call<ITestFrontend::createInputContext>("testapp");
    auto *ic = instance->inputContextManager().findByUUID(uuid);
    auto send = [&](const Key &key) {
        return front->call<ITestFrontend::sendKeyEvent>(uuid, key, false);
    };
    auto type = [&](const std::string &letters) {
        for (char c : letters) {
            FCITX_ASSERT(send(Key((c < 'a' ? "Shift+" : "") + std::string(1, c)))) << c;
        }
    };
    auto expect = [&](const char *text) {
        front->call<ITestFrontend::pushCommitExpectation>(text);
    };
    const Key space(FcitxKey_space), lang(FcitxKey_Hangul), enter(FcitxKey_Return);

    FCITX_ASSERT(instance->inputMethod(ic) == "orot");

    expect("안녕 ");
    type("dkssud");
    FCITX_ASSERT(send(space));

    // Shift를 누른 쌍자음, 그리고 NumLock이 켜진 키보드
    expect("까");
    type("R");
    FCITX_ASSERT(send(Key(FcitxKey_k, KeyState::NumLock)));
    FCITX_ASSERT(!send(enter));

    // 엔터는 확정한 뒤 앱으로도 가야 한다
    expect("가");
    type("rk");
    FCITX_ASSERT(!send(enter));

    // 조합 중 단축키는 글자를 확정하고 앱으로 통과한다
    expect("나");
    type("sk");
    FCITX_ASSERT(!send(Key("Control+c")));

    // 백스페이스는 자모 단위
    expect("가 ");
    type("rks");
    FCITX_ASSERT(send(Key(FcitxKey_BackSpace)));
    FCITX_ASSERT(send(space));

    // 비밀번호 칸은 건드리지 않는다
    ic->setCapabilityFlags(ic->capabilityFlags() | CapabilityFlag::Password);
    FCITX_ASSERT(!send(Key("r")));
    ic->setCapabilityFlags(ic->capabilityFlags().unset(CapabilityFlag::Password));

    // 포커스 이동: 남은 조합이 다음 단어에 섞이지 않는다
    type("rk");
    ic->reset();
    expect("나 ");
    type("sk");
    FCITX_ASSERT(send(space));

    // 한자 키: 조합 중이거나 글자를 선택했을 때만 목록을 연다
    const Key hanja(FcitxKey_Hangul_Hanja);
    FCITX_ASSERT(!send(hanja));
    type("gkrry");
    FCITX_ASSERT(send(hanja));
    FCITX_ASSERT(ic->inputPanel().candidateList()->size() > 2);
    expect("學校");
    FCITX_ASSERT(send(Key("3")));
    FCITX_ASSERT(!ic->inputPanel().candidateList());
    // ESC는 닫기만 하고, 다른 키는 닫고 이어 친다
    type("gkrry");
    FCITX_ASSERT(send(hanja) && send(Key(FcitxKey_Escape)) && send(hanja));
    expect("학교가 ");
    type("rk");
    FCITX_ASSERT(send(space));
    ic->setCapabilityFlags(ic->capabilityFlags() | CapabilityFlag::SurroundingText);
    ic->surroundingText().setText("ㅗ디ㅣㅐ", 4, 0);
    FCITX_ASSERT(send(hanja));
    expect("hello");
    FCITX_ASSERT(send(enter));
    ic->surroundingText().invalidate();
    ic->setCapabilityFlags(ic->capabilityFlags().unset(CapabilityFlag::SurroundingText));

    if (model) {
        expect("pr을 ");
        type("prdmf");
        FCITX_ASSERT(send(space));
    }

    // 두 번 쓴 섞인 말은 다음부터 한/영 키 없이도 나온다
    if (model) {
        for (int i = 0; i < 2; i++) {
            expect("갤럭시");
            type("roffjrtl");
            FCITX_ASSERT(send(lang));
            expect("S ");
            type("S");
            FCITX_ASSERT(send(space));
            FCITX_ASSERT(send(lang));
        }
        expect("가 ");
        type("rk");
        FCITX_ASSERT(send(space));
        expect("갤럭시S ");
        type("roffjrtlS");
        FCITX_ASSERT(send(space));
    }

    // 한/영 전환은 모델이 없어도 된다. 모델이 있으면 갤럭시S 뒤라 이미 영문이다
    if (!model) {
        FCITX_ASSERT(send(lang));
    }
    if (model) {
        expect("hello ");
        type("hello");
        FCITX_ASSERT(send(space));
    } else {
        FCITX_ASSERT(!send(Key("h")));
    }
    FCITX_ASSERT(send(Key(FcitxKey_Alt_R)));
    expect("다 ");
    type("ek");
    FCITX_ASSERT(send(space));

    // 세벌식: 숫자와 기호 글쇠도 자모이고, 숫자 키패드는 숫자다
    auto *orot = instance->addonManager().addon("orot");
    RawConfig layout;
    layout.setValueByPath("Sebeolsik", "True");
    layout.setValueByPath("Dubeolsik", "False");
    orot->setConfig(layout);
    expect("안녕 ");
    type("jfshea");
    FCITX_ASSERT(send(space));
    expect("카 ");
    FCITX_ASSERT(send(Key(FcitxKey_0)));
    type("f");
    FCITX_ASSERT(send(space));
    expect("가3");
    type("kf");
    FCITX_ASSERT(send(Key(FcitxKey_KP_3)));

    // 둘 다 고르면 한/영 키가 두벌식 → 세벌식 → 영문으로 돈다
    layout.setValueByPath("Dubeolsik", "True");
    orot->setConfig(layout);
    std::this_thread::sleep_for(std::chrono::milliseconds(400)); // 2연타가 되지 않게 쉰다
    FCITX_ASSERT(send(Key(FcitxKey_Alt_R))); // 세벌식 → 영문
    std::this_thread::sleep_for(std::chrono::milliseconds(400));
    FCITX_ASSERT(send(Key(FcitxKey_Alt_R))); // → 두벌식
    expect("가 ");
    type("rk");
    FCITX_ASSERT(send(space));
    std::this_thread::sleep_for(std::chrono::milliseconds(400));
    FCITX_ASSERT(send(Key(FcitxKey_Alt_R))); // → 세벌식
    expect("가 ");
    type("kf");
    FCITX_ASSERT(send(space));
    layout.setValueByPath("Sebeolsik", "False");
    orot->setConfig(layout);

    // ESC는 영문으로 바꾸고 앱(vim)에도 전달된다
    FCITX_ASSERT(!send(Key(FcitxKey_Escape)));
    FCITX_ASSERT(send(Key("j")) == model);
    if (model) {
        expect("j");
        FCITX_ASSERT(!send(enter));
    }
}

int main(int argc, char **argv) {
    const bool model = argc > 1 && std::string(argv[1]) == "model";
    setupTestingEnvironment(BINARY_DIR, {BINARY_DIR}, {BINARY_DIR "/data"});
    setenv("XDG_DATA_HOME", model ? BINARY_DIR "/home-model" : BINARY_DIR "/home-broken", 1);
    char a0[] = "testorot", a1[] = "--disable=all", a2[] = "--enable=testim,testfrontend,orot";
    char *args[] = {a0, a1, a2};
    Instance instance(3, args);
    instance.addonManager().registerDefaultLoader(nullptr);
    EventDispatcher dispatcher;
    dispatcher.attach(&instance.eventLoop());
    dispatcher.schedule([&] {
        run(&instance, model);
        instance.exit();
    });
    instance.exec();
    return 0;
}
