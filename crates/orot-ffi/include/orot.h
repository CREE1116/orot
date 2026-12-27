#ifndef OROT_H
#define OROT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct OrotEngineHandle OrotEngineHandle;

typedef struct {
    char *commit;
    char *preedit;
    uint8_t mode;
    bool consume_key;
    bool sync_mode_icon;
} OrotResult;

enum {
    OROT_MODE_KOREAN = 0,
    OROT_MODE_ENGLISH = 1
};

enum {
    OROT_PROFILE_NORMAL = 0,
    OROT_PROFILE_ELECTRON = 1,
    OROT_PROFILE_TERMINAL = 2
};

enum {
    OROT_APP_NORMAL = 0,
    OROT_APP_ELECTRON = 1,
    OROT_APP_TERMINAL = 2
};

enum {
    OROT_KEY_LETTER = 0,
    OROT_KEY_SPACE = 1,
    OROT_KEY_ENTER = 2,
    OROT_KEY_TAB = 3,
    OROT_KEY_BACKSPACE = 4,
    OROT_KEY_ESCAPE = 5,
    OROT_KEY_LANG_SWITCH = 6,
    OROT_KEY_PUNCT = 7,
    OROT_KEY_NAV_BOUNDARY = 8,
    OROT_KEY_FORCED_PUNCT = 9
};

OrotEngineHandle *orot_engine_new(void);
OrotEngineHandle *orot_engine_new_with_model(const char *model_path);
bool orot_engine_has_model(const OrotEngineHandle *handle);
void orot_engine_set_ml_options(OrotEngineHandle *handle, bool auto_switch, bool typo_fix, bool electron_one_syllable_safe);
void orot_engine_set_learning(OrotEngineHandle *handle, bool enabled);
void orot_engine_set_layout(OrotEngineHandle *handle, uint8_t layout); /* 0 두벌식, 1 세벌식 최종, 2 세벌식 390 */
void orot_engine_set_en_layout(OrotEngineHandle *handle, uint8_t layout); /* 0 QWERTY, 1 Colemak, 2 Dvorak */
// 쓰는 언어. 둘 다이면 한국어와 영어를 오간다. 조합 중이 아닐 때 부른다.
void orot_engine_set_languages(OrotEngineHandle *handle, bool korean, bool english);
// 자판 그림에 적을 글자의 유니코드 번호. key는 QWERTY 글자다.
uint32_t orot_layout_face(uint8_t layout, uint8_t key);
uint32_t orot_en_layout_face(uint8_t layout, uint8_t key);
void orot_engine_free(OrotEngineHandle *handle);
void orot_engine_set_app_profile(OrotEngineHandle *handle, uint8_t profile);
void orot_engine_set_esc_to_english(OrotEngineHandle *handle, bool enabled);
uint8_t orot_engine_get_mode(const OrotEngineHandle *handle);
OrotResult orot_engine_set_mode(OrotEngineHandle *handle, uint8_t mode);
OrotResult orot_engine_force_commit(OrotEngineHandle *handle);
void orot_engine_abandon(OrotEngineHandle *handle);
OrotResult orot_engine_handle_key(OrotEngineHandle *handle, uint8_t kind, uint32_t codepoint, bool shift);
OrotResult orot_engine_revert_lang_switch(OrotEngineHandle *handle);
void orot_result_free(OrotResult result);
char *orot_engine_dump_diag(const OrotEngineHandle *handle);
void orot_string_free(char *s);

int32_t orot_engine_load_personal(OrotEngineHandle *handle, const char *path);
int32_t orot_engine_save_personal(const OrotEngineHandle *handle, const char *path);
size_t orot_engine_personal_count(const OrotEngineHandle *handle);
char *orot_engine_dump_personal(const OrotEngineHandle *handle);
bool orot_engine_remove_personal(OrotEngineHandle *handle, const char *key);
void orot_engine_clear_personal(OrotEngineHandle *handle);
int32_t orot_engine_merge_personal(OrotEngineHandle *handle, const char *path);
bool orot_engine_add_word(OrotEngineHandle *handle, const char *word);
bool orot_engine_set_snippet(OrotEngineHandle *handle, const char *key, const char *expansion); /* 빈 expansion은 지우기 */
char *orot_engine_candidates(const OrotEngineHandle *handle, const char *text); /* 글자 \x1f 설명 \x1e ... */
void orot_engine_replace_composition(OrotEngineHandle *handle, const char *picked);

int32_t orot_engine_reload_model(OrotEngineHandle *handle, const char *path);
char *orot_engine_model_label(const OrotEngineHandle *handle);
char *orot_engine_model_version(const OrotEngineHandle *handle);
char *orot_engine_active_packs(const OrotEngineHandle *handle);
void orot_engine_set_ja_options(OrotEngineHandle *handle, bool enabled, bool auto_convert, bool en_particle);
void orot_engine_set_zh_options(OrotEngineHandle *handle, bool enabled, bool auto_convert);
void orot_engine_sync_context(OrotEngineHandle *handle, const char *utf8_before);

#ifdef __cplusplus
}
#endif

#endif // OROT_H
