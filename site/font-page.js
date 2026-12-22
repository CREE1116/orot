// 폰트 페이지: 고르기, 시험지, 글자 검사기, 내려받기, 두 언어
const $id = (id) => document.getElementById(id);
const KB = window.OROT_KB || {};
var lang = 'ko';                 // font-lab.js도 window.lang으로 읽는다
const tr = (ko, en) => (lang === 'en' ? en : ko);

function toggleTheme() {
  const next = document.documentElement.getAttribute('data-theme') === 'dark' ? 'light' : 'dark';
  document.documentElement.setAttribute('data-theme', next);
  try { localStorage.setItem('orot-theme', next); } catch (e) {}
}

// ── 고르기 ──
const FACES = {
  Serif: ['명조', 'Serif', '본명조에서. 붓의 부리가 남은 기본 서체', 'From Noto Serif KR. The default, with brush serifs'],
  Slab: ['슬래브', 'Slab', '함렛에서. 획이 고르고 단단해 긴 글에 좋음', 'From Hahmlet. Even and sturdy, good for long text'],
  Song: ['송명', 'Song', '송명에서. 옛 활자처럼 진하고 개성이 강함', 'From Song Myung. Dark and full of old-type character'],
  Sans: ['고딕', 'Sans', '부리가 없어 작은 글씨와 화면에 좋음', 'No serifs. Good for screens and small sizes'],
  Direct: ['직결', 'Direct', '직접 그린 탈네모 고딕. 한 가지 굵기', 'Our own unboxed gothic. One style only'],
};
const pick = { sets: 3, face: 'Serif', bold: false, italic: false };
const isDirect = () => pick.face === 'Direct';
const SETS = { 3: 'Sebeol', 4: 'Nebeol' };
const familyOf = (face, sets) => (face === 'Direct' ? 'Orot Direct' : `Orot ${SETS[sets]} ${face}`);
const nameOf = (face, sets) => tr(face === 'Direct' ? '오롯 직결' : `${sets === 3 ? '오롯세벌' : '오롯네벌'} ${FACES[face][0]}`, familyOf(face, sets));
const fileOf = () => isDirect() ? 'OrotDirect'
  : `Orot${SETS[pick.sets]}-${pick.face}${pick.bold || pick.italic ? '-' : ''}${pick.bold ? 'Bold' : ''}${pick.italic ? 'Italic' : ''}`;
const pathOf = () => (isDirect() ? 'assets/' : 'assets/fonts/') + fileOf() + '.woff2';
const styleName = () => pick.bold && pick.italic ? tr('볼드 기울임', 'Bold Italic') : pick.bold ? tr('볼드', 'Bold') : pick.italic ? tr('기울임', 'Italic') : tr('기본', 'Regular');
const cssText = () => `@font-face {
  font-family: "${familyOf(pick.face, pick.sets)}";
  src: url("./${fileOf()}.woff2") format("woff2");
  font-weight: ${pick.bold && !isDirect() ? 700 : 400};
  font-style: ${pick.italic && !isDirect() ? 'italic' : 'normal'};
  font-display: swap;
}`;

let lastLab = 'Serif';
function render(part) {
  const direct = isDirect(), main = $id('top').style, family = familyOf(pick.face, pick.sets);
  main.setProperty('--direct', `"${family}", var(--font)`);
  main.setProperty('--fw', pick.bold && !direct ? 700 : 400);
  main.setProperty('--fs', pick.italic && !direct ? 'italic' : 'normal');
  for (const b of $id('pk-sets').children) { b.setAttribute('aria-pressed', +b.dataset.v === pick.sets); b.disabled = direct; }
  for (const b of $id('pk-face').children) b.setAttribute('aria-pressed', b.dataset.v === pick.face);
  for (const b of document.querySelectorAll('.pk-style button')) { b.setAttribute('aria-pressed', pick[b.dataset.v]); b.disabled = direct; }
  $id('pick-name').textContent = direct ? `${nameOf('Direct')} · 19 KB` : `${nameOf(pick.face, pick.sets)} ${styleName()} · ${KB[fileOf()]} KB`;

  $id('face-grid').replaceChildren(...Object.entries(FACES).map(([k, [ko, en, dko, den]]) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'face-card'; b.dataset.v = k;
    b.setAttribute('aria-pressed', k === pick.face);
    const s = document.createElement('span'), n = document.createElement('b'), d = document.createElement('small');
    s.className = 'face-sample'; s.textContent = '종이 위에 남은 값'; s.style.fontFamily = `"${familyOf(k, pick.sets)}"`;
    if (k === 'Direct') s.style.cssText += 'font-weight:400;font-style:normal';
    n.textContent = tr(ko, en); d.textContent = tr(dko, den);
    b.append(s, n, d);
    return b;
  }));

  $id('dl-name').textContent = nameOf(pick.face, pick.sets);
  $id('dl-desc').textContent = FACES[pick.face][lang === 'en' ? 3 : 2];
  const zip = `Orot${SETS[pick.sets]}-${pick.face}.zip`, a = $id('dl-main'), w = $id('dl-woff');
  a.href = direct ? 'assets/OrotDirect.ttf' : 'assets/fonts/' + zip;
  a.textContent = direct ? tr('TTF 받기 (418 KB)', 'Download TTF (418 KB)') : tr(`네 스타일 모두 받기 (ZIP ${KB[zip]} KB)`, `Download all four styles (ZIP, ${KB[zip]} KB)`);
  w.href = pathOf();
  w.textContent = direct ? 'WOFF2 (19 KB)' : `${styleName()} WOFF2 (${KB[fileOf()]} KB)`;
  $id('css-snippet').textContent = cssText();
  $id('dl-rows').replaceChildren(...Object.keys(FACES).map((k) => {
    const row = document.createElement('tr'), h = document.createElement('th');
    h.scope = 'row'; h.textContent = tr(FACES[k][0], FACES[k][1]); row.append(h);
    const cell = (href, text, span) => {
      const td = document.createElement('td'), l = document.createElement('a');
      l.href = href; l.download = ''; l.textContent = text; td.colSpan = span; td.append(l); row.append(td);
    };
    if (k === 'Direct') cell('assets/OrotDirect.ttf', 'TTF 418 KB', 2);
    else for (const s of [3, 4]) cell(`assets/fonts/Orot${SETS[s]}-${k}.zip`, `ZIP ${KB[`Orot${SETS[s]}-${k}.zip`]} KB`, 1);
    return row;
  }));
  const inkRow = document.createElement('tr'), inkHead = document.createElement('th');
  inkHead.scope = 'row'; inkHead.textContent = tr('잉크 (네 서체 모두)', 'Ink (all four faces)'); inkRow.append(inkHead);
  for (const s of [3, 4]) {
    const td = document.createElement('td'), l = document.createElement('a');
    l.href = `https://github.com/CREE1116/orot-fonts/releases/latest/download/Orot${SETS[s]}-Ink.zip`; l.textContent = 'ZIP (GitHub)';
    td.append(l); inkRow.append(td);
  }
  $id('dl-rows').append(inkRow);
  if (!direct) lastLab = pick.face;        // 직결은 활자 데이터가 없어 체험은 마지막 서체로 남는다
  FontLab.set({ sets: pick.sets, name: lastLab, bold: pick.bold, italic: pick.italic });
}
$id('pk-sets').addEventListener('click', (e) => { if (e.target.dataset.v) { pick.sets = +e.target.dataset.v; render(); } });
$id('pk-face').addEventListener('click', (e) => { if (e.target.dataset.v) { pick.face = e.target.dataset.v; render(); } });
document.querySelectorAll('.pk-style').forEach((g) => g.addEventListener('click', (e) => { const k = e.target.dataset.v; if (k) { pick[k] = !pick[k]; render(); } }));
$id('face-grid').addEventListener('click', (e) => {
  const b = e.target.closest('.face-card');
  if (!b) return;
  pick.face = b.dataset.v; render();
  $id('face-grid').querySelector(`[data-v="${pick.face}"]`).focus({ preventScroll: true });
});

function copyCss() {
  const btn = $id('copy-css-btn');
  navigator.clipboard?.writeText(cssText()).then(() => {
    btn.textContent = tr('복사됨', 'Copied');
    setTimeout(() => { btn.textContent = tr('복사', 'Copy'); }, 1400);
  });
}

// ── 시험지 ──
const area = $id('tester-area'), stage = $id('tester-stage');
for (const [id, prop, show] of [['size', 'fontSize', (v) => v + 'px'], ['lh', 'lineHeight', (v) => (v / 100).toFixed(2)], ['ls', 'letterSpacing', (v) => (v / 100).toFixed(2) + 'em']]) {
  $id(id + '-range').addEventListener('input', (e) => { area.style[prop] = $id(id + '-val').textContent = show(e.target.value); });
}
function setSwatch(mode) {
  stage.classList.remove('theme-carbon', 'theme-red');
  if (mode !== 'paper') stage.classList.add('theme-' + mode);
  document.querySelectorAll('.swatch').forEach((s) => s.classList.toggle('active', s.dataset.sw === mode));
}
const SAMPLES = [
  ['겹받침', 'Clusters', '읽 앉 않 삶 밟 없 닳 뚫 값 깎 있\n쌍자음과 겹받침도 두 번 쳐서 만든다.'],
  ['긴 글', 'Running text', '동해물과 백두산이 마르고 닳도록\n작은 일도 무시하지 않고 최선을 다해야 한다.'],
  ['한영', 'Mixed', 'GitHub에 PR을 올리고 Slack으로 공유했습니다.\nNotion에서 정리한 문서를 PDF로 내보냈어요.'],
];
function drawSamples() {
  $id('samples').replaceChildren(...SAMPLES.map(([ko, en, text]) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'keycap'; b.style.fontFamily = 'var(--font)'; b.textContent = tr(ko, en);
    b.onclick = () => { area.value = text; };
    return b;
  }));
}
function syncSound() {
  const on = window.OrotTypewriter ? OrotTypewriter.isEnabled() : false;
  $id('sound-btn').classList.toggle('on', on);
  $id('sound-btn').setAttribute('aria-pressed', on);
  $id('sound-label').textContent = on ? tr('소리 켬', 'Sound on') : tr('소리 끔', 'Sound off');
}
function toggleSound() { window.OrotTypewriter?.toggle(); syncSound(); }
for (const el of [area, $id('editable-hero'), $id('ink-text')]) el.addEventListener('keydown', (e) => {
  if (e.metaKey || e.ctrlKey || e.altKey || !(e.key.length === 1 || ['Enter', 'Backspace', 'Process'].includes(e.key))) return;
  window.OrotTypewriter?.playKey({ Enter: 'enter', ' ': 'space', Backspace: 'backspace' }[e.key] || 'char');
});

// ── 글자 검사기 ──
const GLYPHS = {
  jamo: [...'ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ가나다라마바사아자차카타파하고노도로구누두루과귀왜웨의'],
  double: [...'깎쌍짱값닭삶밟없읊앉않닳뚫맑읽넓짧싫많끊몫넋얹훑핥괜했됐있었'],
  latin: [...'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789'],
  punct: [...'`「」『』·–—…~()[]{}.,;:!?\'"-/→%@#&+='],
};
let toast;
function inspectGlyph(ch) {
  $id('loupe-char').textContent = ch;
  $id('loupe-code').textContent = 'U+' + ch.codePointAt(0).toString(16).toUpperCase().padStart(4, '0');
}
function showGlyphs(key) {
  document.querySelectorAll('[data-gset]').forEach((b) => b.classList.toggle('active', b.dataset.gset === key));
  inspectGlyph(GLYPHS[key][0]);
  $id('glyph-grid').replaceChildren(...GLYPHS[key].map((ch) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'glyph-cell'; b.textContent = ch;
    b.onmouseenter = b.onfocus = () => inspectGlyph(ch);
    b.onclick = () => {
      inspectGlyph(ch); area.value += ch;
      $id('glyph-toast').textContent = tr(`시험지에 ${ch} 추가`, `Added ${ch}`);
      clearTimeout(toast); toast = setTimeout(() => { $id('glyph-toast').textContent = ''; }, 1400);
    };
    return b;
  }));
}

// ── 두 언어: 한국어는 문서에 적힌 그대로, 영어만 여기 둔다 ──
const EN = {
  nav_ime: 'IME', nav_font: 'Typeface', nav_download: 'Download',
  hero_sub: 'A typewriter strikes every slug on the same spot and moves the paper to assemble a syllable. Orot Sebeol (3-set) and Orot Nebeol (4-set) are Hangul typefaces that keep that constraint. You can edit the line above.',
  cta_try: 'Try the slugs', cta_get: 'Get the fonts',
  pick_label: 'Choose a typeface', pick_sets: 'Slug sets', pick_face: 'Typeface', pick_style: 'Style', s3: '3-set', s4: '4-set',
  n_Serif: 'Serif', n_Slab: 'Slab', n_Song: 'Song', n_Sans: 'Sans', n_Direct: 'Direct',
  regular: 'Regular', bold: 'Bold', italic: 'Italic', bolditalic: 'Bold Italic',
  k1: 'Striking', st_t: 'The slugs stay put. The paper moves.',
  st_p: 'Initials, vowels and finals each land only in their own window. Type different syllables and you will see why some of them end up off-centre.',
  st_label: 'Slugs being struck one at a time', st_in: 'Text to type', st_rng: 'Strike order', st_step: 'One strike', st_ghost: 'Overlay every slug',
  k2: 'Sets', du_t: 'Three sets or four: one extra row of vowels.',
  du_p: 'A slug for every syllable would look natural but cost a fortune, so typewriters settled for a few sets. Add and remove the final consonant and watch the red vowel.',
  du_n1: 'All 11,172 syllables from', du_n2: ' slugs.', du_l1: 'Syllable', du_l2: 'Final consonant', du_none: 'No final',
  k3: 'Bold & italic', mx_t: 'Strike twice for bold. Tilt the head for italic.',
  mx_p: 'Regular is a thin skeleton thickened evenly. Bold is the same slug struck once more, a little to the side, so only the vertical strokes gain weight. Italic tilts the head the slugs are cut into. It is a rotation, not a slant, so horizontal strokes tilt too.',
  mx_label: 'Slugs thickened, double-struck and turned', mx_words: 'Word', mx_bones: 'Show skeleton and original spots',
  mx_k1: 'Thicken', mx_d1: 'The weight cut into the slug itself. Regular is 0, and at the far left only the skeleton remains. Bold does not change it.',
  mx_k2: 'Double strike', mx_d2: 'Moves the paper this far and strikes again. The advance width stays the same.',
  mx_hc: 'Typebar head. Shift strikes the red one', mx_hl: 'A typebar head with two slugs, one above the other, tilting',
  mx_k3: 'Tilt the head', mx_d3: 'The head on a typebar carries two slugs, and Shift strikes the upper one. When the head tilts, the upper slug swings right and the lower one left, so some finals drift more than others.',
  k4: 'Ink', ink_t: 'No letter strikes the same way twice.',
  ink_p: 'Ink pools, then runs dry. The Ink fonts move the density between nine levels with every strike, so even repeated letters come out different. You can also loosen the typebars so each slug lands slightly off. Edit the sentence and see. Available for all four faces and every style.',
  ink_l: 'Ink effect', ink0: 'Clean', ink1: 'Bleed', ink2: 'Light strike', ink3: 'Drifting', ink4: 'Loose typebars',
  k5: 'Typefaces', fc_t: 'Five typefaces, one set of rules.',
  fc_p: 'The letterforms differ, but the striking rules and widths are shared (Direct has its own widths). Pick one and the whole page changes.',
  k6: 'Test sheet', ts_t: 'Type something.', ctrl_size: 'Size', ctrl_lh: 'Leading', ctrl_ls: 'Tracking', sw_l: 'Paper colour',
  k7: 'Glyphs', gl_title: 'One glyph at a time.', gl_sub: 'Select a glyph to enlarge it and add it to the test sheet.',
  gt_jamo: 'Consonants & vowels', gt_double: 'Doubles & clusters', gt_latin: 'Latin & digits', gt_punct: 'Punctuation', loupe_hint: 'Select to add',
  k8: 'Download', dl_title: 'Get the fonts.', dl_sub: 'Free for personal, commercial and web use. You may modify and share them (SIL OFL 1.1).', btn_copy: 'Copy',
  sp1_k: 'Coverage', sp1_d: '11,172 Hangul syllables, 51 compatibility jamo, macOS decomposed jamo, Latin, digits, punctuation and symbols. Each package has Regular, Bold, Italic and Bold Italic.',
  sp2_k: 'Sources', sp2_d: 'Slugs were remade from Noto Serif KR (Serif), Hahmlet (Slab), Song Myung (Song) and an OFL sans by IBM Corp. (Sans). Direct pairs our own Hangul with Latin from Noto Sans Mono.',
  sp3_k: 'License', back: 'Back to the Orot IME',
};
const KO = {};
document.querySelectorAll('[data-i18n]').forEach((el) => { KO[el.dataset.i18n] ??= el.innerHTML; });
document.querySelectorAll('[data-i18n-label]').forEach((el) => { KO['@' + el.dataset.i18nLabel] ??= el.getAttribute('aria-label'); });

function setLang(next) {
  lang = next;
  document.documentElement.lang = next;
  for (const l of ['ko', 'en']) $id('btn-' + l).classList.toggle('active', l === next);
  document.querySelectorAll('[data-i18n]').forEach((el) => { el.innerHTML = (next === 'en' && EN[el.dataset.i18n]) || KO[el.dataset.i18n]; });
  document.querySelectorAll('[data-i18n-label]').forEach((el) => { const k = el.dataset.i18nLabel; el.setAttribute('aria-label', (next === 'en' && EN[k]) || KO['@' + k]); });
  drawSamples(); syncSound(); render();
}
showGlyphs('jamo');
setLang('ko');
