// 폰트 페이지 체험. 활자 윤곽과 수치는 tools/font/build_family.py가 폰트와 함께 내보낸 것을 그대로 쓴다.
(function () {
  const $ = (id) => document.getElementById(id);
  const NS = 'http://www.w3.org/2000/svg';
  const svg = (tag, attrs = {}, parent) => {
    const e = document.createElementNS(NS, tag);
    for (const k in attrs) e.setAttribute(k, attrs[k]);
    if (parent) parent.appendChild(e);
    return e;
  };
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const t = (ko, en) => (window.lang === 'en' ? en : ko);
  const CHO = [...'ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ'], JUNG = [...'ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ'];
  const JONG = [...' ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ'];
  const SPLIT = { ㄲ: 'ㄱㄱ', ㄸ: 'ㄷㄷ', ㅃ: 'ㅂㅂ', ㅆ: 'ㅅㅅ', ㅉ: 'ㅈㅈ', ㄳ: 'ㄱㅅ', ㄵ: 'ㄴㅈ', ㄶ: 'ㄴㅎ', ㄺ: 'ㄹㄱ', ㄻ: 'ㄹㅁ', ㄼ: 'ㄹㅂ', ㄽ: 'ㄹㅅ', ㄾ: 'ㄹㅌ', ㄿ: 'ㄹㅍ', ㅀ: 'ㄹㅎ', ㅄ: 'ㅂㅅ', ㅘ: 'ㅗㅏ', ㅙ: 'ㅗㅐ', ㅚ: 'ㅗㅣ', ㅝ: 'ㅜㅓ', ㅞ: 'ㅜㅔ', ㅟ: 'ㅜㅣ', ㅢ: 'ㅡㅣ' };
  const parts = (x) => [...(SPLIT[x] || x)];
  const TWIN = new Set([1, 4, 8, 10, 13]);

  // 스타일 수치도 빌더의 FACES와 같다
  const styleOf = (bold, italic) => ({ grow: 0, strike: bold ? 18 : 0, turn: italic ? 6 : 0 });

  // 데이터에도 이 파일의 ?v=를 붙인다: 브라우저에 남은 옛 데이터가 새 코드와 섞이면 멈춘다
  const VER = new URL(document.currentScript.src).search;
  const SETS = { 3: 'Sebeol', 4: 'Nebeol' };
  const cache = {};
  const load = (sets, face) => {
    const name = `Orot${SETS[sets]}-${face}`;
    return cache[name] ??= fetch(`assets/fonts/${name}.json${VER}`).then((r) => {
      if (!r.ok) throw new Error(name);
      return r.json();
    }).catch((e) => { delete cache[name]; throw e; });
  };

  // 글을 활자 타격 목록으로 푼다. at: 종이가 움직인 거리(첫 글자 왼쪽 기준)
  function compose(lab, text) {
    const hits = [], cells = [];
    let pen = 0;
    for (const ch of text) {
      const k = ch.codePointAt(0) - 0xac00;
      if (ch === ' ') { pen += 255; continue; }
      if (k < 0 || k > 11171) continue;
      const c = Math.floor(k / 588), v = Math.floor((k % 588) / 28), j = k % 28;
      const push = TWIN.has(c) ? lab.push : 0, open = !j, start = hits.length;
      const add = (ids, letters, role, base, step) => ids.forEach((id, n) =>
        hits.push({ id, at: pen + base + n * step, role, letter: letters[n], again: n > 0 && step > 0, push: base, open, ch }));
      add(lab.cho[c], parts(CHO[c]), 'cho', 0, lab.step);
      add((open ? lab.open : lab.closed)[v], parts(JUNG[v]), 'jung', push, 0);
      if (j) add(lab.jong[j], parts(JONG[j]), 'jong', push, lab.cluster);
      cells.push({ ch, x: pen, w: lab.adv[v] + push, from: start, to: hits.length });
      pen += lab.adv[v] + push;
    }
    return { hits, cells, width: pen };
  }

  // 활자 하나. 화면에서도 빌더와 같은 순서로 만든다: 살 붙이기 -> 돌리기 -> 겹쳐치기
  function slug(lab, id, s, parent) {
    const g = svg('g', {}, parent);
    const [d, path] = lab.slugs[id], w = Math.max(0, d + s.grow) * 2;
    const a = s.turn * Math.PI / 180, up = lab.upper.includes(id);
    const mx = up ? lab.head * Math.sin(a) : 0, my = up ? lab.head * (Math.cos(a) - 1) : 0;
    for (const side of s.strike || lab.rise ? [-0.5, 0.5] : [0]) {
      svg('path', { d: path, transform: `translate(${side * s.strike + mx} ${side * lab.rise + my}) rotate(${-s.turn} ${lab.body})`, 'stroke-width': w.toFixed(1), class: 'slug' }, g);
    }
    return g;
  }

  // ── 1. 찍는 법 ──────────────────────────────────────────────
  const HX = 560, FLOOR = 830;          // 타자 머리는 화면의 HX에 고정, 움직이는 것은 종이다
  const BOXES = {
    3: { cho: [[24, 514, 344, 774]], jung: [[384, 390, 596, 782], [18, 364, 358, 472]], jong: [[30, 116, 336, 326]] },
    4: { cho: [[18, 504, 326, 752]], jung: [[384, 180, 596, 755], [18, 240, 366, 462]], jong: [[44, 118, 350, 322]] },
  };
  const strike = { n: 0, lab: null, job: 0, seen: false };
  const paper = $('st-paper'), head = $('st-head'), ghosts = $('st-ghosts');

  function paperTo(x) { paper.style.transform = `translateX(${HX - x}px)`; }

  function drawHead() {
    head.replaceChildren();
    const names = { cho: t('초성', 'initial'), jung: t('모음', 'vowel'), jong: t('받침', 'final') };
    for (const role in names) BOXES[face.sets][role].forEach(([x0, y0, x1, y1], n) => {
      svg('rect', { x: x0 - 8, y: FLOOR - y1 - 8, width: x1 - x0 + 16, height: y1 - y0 + 16, rx: 14, class: 'st-box', 'data-role': role }, head);
      if (!n) svg('text', { x: role === 'jung' ? x1 + 20 : x0 - 20, y: FLOOR - (y0 + y1) / 2 + 9, class: 'st-label', 'text-anchor': role === 'jung' ? 'start' : 'end' }, head).textContent = names[role];
    });
    ghosts.replaceChildren();
    if (!$('st-ghost').classList.contains('active')) return;
    const L = strike.lab, all = new Set([...L.cho.filter((_, i) => !TWIN.has(i)), ...L.open, ...L.closed, ...L.jong.filter((x) => x.length === 1)].flat());
    for (const id of all) slug(L, id, styleOf(face.bold, face.italic), ghosts);
  }

  function say(hit, end) {
    if (!hit) return end ? t('다 쳤습니다. 활자는 제자리에서만 찍혔고, 움직인 것은 종이뿐입니다.', 'Done. Every slug struck its own fixed spot; only the paper moved.')
      : t('치기를 누르면 활자가 하나씩 찍힙니다.', 'Press Type to strike one slug at a time.');
    const L = strike.lab;
    if (hit.role === 'cho') return hit.again
      ? t(`${hit.letter}을 한 번 더. 활자는 그대로, 종이만 ${L.step} 옆으로.`, `${hit.letter} again. Same slug; the paper moves ${L.step}.`)
      : t(`초성 ${hit.letter}. 어떤 모음이 올지 모르는 채 늘 같은 자리에 찍힙니다.`, `Initial ${hit.letter}. It lands on the same spot, whatever vowel follows.`);
    if (hit.role === 'jung') return hit.push
      ? t(`쌍자음 뒤라 종이를 ${hit.push} 더 밀고 모음 ${hit.letter}.`, `After a double initial, push the paper ${hit.push} more, then vowel ${hit.letter}.`)
      : face.sets === 4 ? (hit.open ? t(`받침이 없으니 긴 모음 ${hit.letter} 활자.`, `No final here, so the long ${hit.letter} slug.`) : t(`받침이 있으니 짧은 모음 ${hit.letter} 활자.`, `A final follows, so the short ${hit.letter} slug.`))
        : t(`모음 ${hit.letter}. 받침이 있든 없든 같은 활자입니다.`, `Vowel ${hit.letter}. Same slug with or without a final.`);
    return hit.again ? t(`받침 ${hit.letter}을 이어서. 종이만 ${L.cluster} 옆으로.`, `Second final ${hit.letter}. The paper moves ${L.cluster}.`)
      : t(`받침 ${hit.letter}. 위 글자 너비와 상관없이 정해진 자리에.`, `Final ${hit.letter}, on its fixed spot below.`);
  }

  function showStrike(n, land) {
    const { hits, width } = strike.set, last = hits[n - 1];
    strike.n = n;
    strike.els.forEach((e, i) => {
      e.classList.toggle('on', i < n);
      e.classList.toggle('hot', i === n - 1);
      e.classList.toggle('land', land && i === n - 1 && !calm);
    });
    [...$('st-chips').children].forEach((e, i) => { e.classList.toggle('hit', i < n); e.classList.toggle('now', i === n - 1); });
    head.querySelectorAll('.st-box').forEach((b) => b.classList.toggle('hot', !!last && b.dataset.role === last.role));
    $('st-range').value = n;
    $('st-count').textContent = `${n} / ${hits.length}`;
    $('st-say').textContent = say(last);
    paperTo(last ? last.at : 0);
    if (!last && n === 0) paperTo(0);
    strike.width = width;
  }

  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  function stop() { strike.job++; syncPlay(false); }
  function syncPlay(on) { strike.on = on; $('st-play').textContent = on ? t('멈춤', 'Stop') : t('치기', 'Type'); }

  async function play(sound) {
    const job = ++strike.job, hits = strike.set.hits;
    if (strike.n >= hits.length) showStrike(0);
    syncPlay(true);
    for (let k = strike.n; k < hits.length; k++) {
      paperTo(hits[k].at);
      await wait(calm ? 60 : 190);
      if (job !== strike.job) return;
      showStrike(k + 1, true);
      if (sound && window.OrotTypewriter) OrotTypewriter.playKey('char');
      await wait(calm ? 240 : 330);
      if (job !== strike.job) return;
    }
    paperTo(strike.set.width);
    head.querySelectorAll('.hot').forEach((b) => b.classList.remove('hot'));
    strike.els.forEach((e) => e.classList.remove('hot'));
    $('st-say').textContent = say(null, true);
    syncPlay(false);
  }

  async function setupStrike(keep) {
    const job = ++strike.job;
    syncPlay(false);
    const lab = await load(face.sets, face.name);
    if (job !== strike.job) return;
    strike.lab = lab;
    strike.set = compose(lab, $('st-input').value);
    const sheet = $('st-sheet'), ink = $('st-ink');
    sheet.setAttribute('width', strike.set.width + 900);
    ink.replaceChildren();
    strike.els = strike.set.hits.map((h) => {
      const g = svg('g', { transform: `translate(${h.at} 0)` }, ink);
      const hit = svg('g', { class: 'st-hit' }, g);
      slug(lab, h.id, styleOf(face.bold, face.italic), hit);
      return hit;
    });
    $('st-chips').replaceChildren(...strike.set.hits.map((h, i) => {
      const b = document.createElement('button');
      b.type = 'button'; b.className = 'keycap'; b.textContent = h.letter;
      b.onclick = () => { strike.seen = true; stop(); showStrike(i + 1, true); };
      return b;
    }));
    $('st-range').max = strike.set.hits.length;
    $('st-play').disabled = $('st-step').disabled = !strike.set.hits.length;
    drawHead();
    showStrike(keep ? strike.set.hits.length : 0);
    if (!strike.set.hits.length) $('st-say').textContent = t('한글을 써 주세요.', 'Type some Hangul.');
  }

  $('st-play').onclick = () => { strike.seen = true; strike.on ? stop() : play(true); };
  $('st-step').onclick = () => {
    strike.seen = true;
    stop();
    showStrike(strike.n >= strike.set.hits.length ? 1 : strike.n + 1, true);
    if (window.OrotTypewriter) OrotTypewriter.playKey('char');
  };
  $('st-range').oninput = (e) => { strike.seen = true; stop(); showStrike(+e.target.value); };
  $('st-input').oninput = () => { strike.seen = true; setupStrike(true); };
  $('st-ghost').onclick = (e) => { e.target.setAttribute('aria-pressed', e.target.classList.toggle('active')); drawHead(); };

  // ── 2. 세 벌과 네 벌 ────────────────────────────────────────
  const duel = { base: '가', jong: 0 };
  async function drawDuel() {
    const labs = await Promise.all([3, 4].map((s) => load(s, face.name)));
    const code = duel.base.codePointAt(0) + duel.jong;
    labs.forEach((lab, i) => {
      const g = $(`du-${i + 3}`);
      g.replaceChildren();
      const { hits, width } = compose(lab, String.fromCodePoint(code));
      const v = (duel.base.codePointAt(0) - 0xac00) % 588 / 28;
      const root = svg('g', { transform: `translate(${330 - width / 2} 0)` }, g);
      if (i && duel.jong === 0) lab.closed[v].forEach((id) => slug(lab, id, styleOf(false, face.italic), svg('g', { class: 'du-shadow' }, root)));
      hits.forEach((h) => slug(lab, h.id, styleOf(face.bold, face.italic), svg('g', { class: `du-${h.role}`, transform: `translate(${h.at} 0)` }, root)));
      $(`du-${i + 3}-n`).textContent = lab.slugs.length;
    });
    $('du-3-d').textContent = t('받침이 붙어도 모음 활자는 그대로입니다. 받침이 없으면 아래가 빕니다.', 'The vowel slug never changes. Without a final, the space below stays empty.');
    $('du-4-d').textContent = duel.jong
      ? t('받침 자리를 내주려고 짧은 모음 활자를 골라 칩니다.', 'The short vowel slug is chosen to make room for the final.')
      : t('받침이 없으면 긴 모음 활자를 골라 칩니다. 흐린 붉은색이 받침 있을 때의 짧은 모음입니다.', 'With no final, the long vowel slug is chosen. The faint red one is the short version.');
  }
  const seg = (id, fn) => $(id).addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    [...$(id).children].forEach((x) => x.setAttribute('aria-pressed', x === b));
    fn(b.dataset.v);
  });
  seg('du-base', (v) => { duel.base = v; drawDuel(); });
  seg('du-jong', (v) => { duel.jong = +v; drawDuel(); });

  // ── 3. 볼드와 기울임 ───────────────────────────────────────
  const mix = { word: '글밭', grow: 0, strike: 0, turn: 0, job: 0, seen: false };
  const PRESET = { regular: [0, 0, 0], bold: [0, 18, 0], italic: [0, 0, 6], bolditalic: [0, 18, 6] };
  async function drawMix() {
    const lab = await load(face.sets, face.name), g = $('mx-ink');
    const { hits, cells, width } = compose(lab, mix.word);
    $('mx-svg').setAttribute('viewBox', `-90 -10 ${Math.max(1000, width + 230)} 910`);
    g.replaceChildren();
    $('mx-bone').replaceChildren();
    for (const h of hits) {
      slug(lab, h.id, mix, svg('g', { transform: `translate(${h.at} 0)` }, g));
      // 뼈대는 살을 뺀 것: grow로 붙인 폭을 정확히 없앤다
      slug({ ...lab, rise: 0 }, h.id, { grow: -99, strike: 0, turn: mix.turn }, svg('g', { transform: `translate(${h.at - mix.strike / 2} ${-lab.rise / 2})` }, $('mx-bone')));
    }
    const r = $('mx-rule');
    r.replaceChildren();
    for (const c of cells) {
      // 점선은 기울기 전 자리, 굵은 줄은 헤드 위쪽 글자가 밀린 길
      for (let i = c.from; i < c.to; i++) {
        const h = hits[i], q = g.children[i].querySelector('path').getBBox();
        svg('rect', { x: q.x + h.at, y: q.y, width: q.width, height: q.height, class: 'mx-from' }, $('mx-bone'));
        if (lab.upper.includes(h.id) && mix.turn) {
          const x = q.x + h.at + q.width / 2;
          svg('path', { d: `M${x} ${q.y - 18}h${lab.head * Math.sin(mix.turn * Math.PI / 180)}`, class: 'mx-arc' }, $('mx-bone'));
        }
      }
      svg('path', { d: `M${c.x + 6} 806v26M${c.x + 6} 819H${c.x + c.w - 6}M${c.x + c.w - 6} 806v26`, class: 'mx-line' }, r);
      svg('text', { x: c.x + c.w / 2, y: 872, 'text-anchor': 'middle', class: 'mx-num' }, r).textContent = c.w;
    }
    drawHead2(lab);
    for (const [k, unit] of [['grow', ''], ['strike', ''], ['turn', '°']]) {
      $(`mx-${k}`).value = mix[k];
      $(`mx-${k}-v`).textContent = (k === 'grow' && mix[k] > 0 ? '+' : '') + (+mix[k]).toFixed(k === 'strike' ? 0 : 1) + unit;
    }
    const now = Object.keys(PRESET).find((p) => PRESET[p].every((v, i) => Math.abs(v - [mix.grow, mix.strike, mix.turn][i]) < 0.05));
    [...$('mx-preset').children].forEach((b) => b.setAttribute('aria-pressed', b.dataset.v === now));
  }
  // 활자대 끝의 헤드: 위아래 두 글자가 헤드의 중심을 축으로 함께 기운다
  function drawHead2(lab) {
    const root = $('mx-head'), [bx, by] = lab.body, half = lab.head / 2, deg = mix.turn, a = deg * Math.PI / 180;
    root.replaceChildren();
    svg('path', { d: 'M0 -1040V1000', class: 'mx-from' }, root);
    const h = svg('g', { transform: `rotate(${-deg})` }, root);
    svg('path', { d: 'M-70 -930L-95 -1500H95L70 -930Z', class: 'mx-arm' }, h);
    svg('rect', { x: -330, y: -940, width: 660, height: 1880, rx: 50, class: 'mx-block' }, h);
    const [low, high] = face.sets === 3 ? [lab.jong[8][0], lab.jong[25][0]] : [lab.cho[16][0], lab.jong[25][0]];
    [[low, -half], [high, half]].forEach(([id, y], i) => {
      slug(lab, id, { grow: mix.grow, strike: 0, turn: 0 }, svg('g', { transform: `translate(${-bx} ${y - by})`, class: i ? 'mx-up' : '' }, h));
      if (!deg) return;
      const x = half * Math.sin(a) * (i ? 1 : -1), yy = i ? 1010 : -1010;
      svg('path', { d: `M0 ${yy}h${x * 1010 / half}`, class: 'mx-arc' }, root);
    });
    svg('path', { d: 'M-40 0H40M0 -40V40', class: 'mx-cross' }, root);
  }
  function glide(to, ms = 520) {
    const job = ++mix.job, from = [mix.grow, mix.strike, mix.turn], t0 = performance.now();
    return new Promise((done) => {
      const step = (now) => {
        if (job !== mix.job) return done(false);
        const p = calm ? 1 : Math.min(1, (now - t0) / ms), e = 1 - (1 - p) ** 3;
        [mix.grow, mix.strike, mix.turn] = from.map((v, i) => v + (to[i] - v) * e);
        drawMix();
        p < 1 ? requestAnimationFrame(step) : done(true);
      };
      requestAnimationFrame(step);
    });
  }
  $('mx-preset').addEventListener('click', (e) => { const v = e.target.dataset?.v; if (v) { mix.seen = true; glide(PRESET[v]); } });
  for (const k of ['grow', 'strike', 'turn']) $(`mx-${k}`).oninput = (e) => { mix.seen = true; mix.job++; mix[k] = +e.target.value; drawMix(); };
  seg('mx-word', (v) => { mix.word = v; drawMix(); });
  $('mx-bones').onclick = (e) => { const on = e.target.classList.toggle('active'); e.target.setAttribute('aria-pressed', on); $('mx-bone').style.display = on ? '' : 'none'; };

  // ── 4. 잉크: 폰트가 커서(약 0.7MB) 이 절이 가까워지면 받는다 ─────────
  let inkMode = 'ss03', inkNear = false, shake = false;
  async function setInk() {
    const el = $('ink-text'), base = `Orot ${SETS[face.sets]} ${face.name}`, fam = `${base} Ink`;
    if (!inkNear) return;
    $('ink-shake').disabled = !inkMode;
    if (!inkMode) { el.style.fontFamily = `"${base}"`; el.style.fontFeatureSettings = 'normal'; $('ink-note').textContent = ''; return; }
    const mode = inkMode;
    if (!document.fonts.check(`20px "${fam}"`)) $('ink-note').textContent = t('잉크를 묻히는 중…', 'Inking…');
    try {
      const got = await document.fonts.load(`20px "${fam}"`, '가');
      if (!got.length) throw new Error(fam);
    } catch (e) { $('ink-note').textContent = t('폰트를 받지 못했습니다. 다시 눌러 주세요.', 'Could not load the font. Try again.'); return; }
    if (mode !== inkMode || fam !== `Orot ${SETS[face.sets]} ${face.name} Ink`) return;
    el.style.fontFamily = `"${fam}"`;
    const on = [inkMode, shake && 'ss04'].filter(Boolean).map((x) => `"${x}"`).join(', ');
    el.style.fontFeatureSettings = on;
    $('ink-note').textContent = inkMode === 'ss03' && !shake ? t('설정 없이 나오는 기본 모습', 'The default, no settings needed') : `font-feature-settings: ${on.replace('"ss03", ', '')}`;
  }
  seg('ink-mode', (v) => { inkMode = v; inkNear = true; setInk(); });
  $('ink-shake').onclick = (e) => { shake = !shake; e.target.classList.toggle('active', shake); e.target.setAttribute('aria-pressed', shake); inkNear = true; setInk(); };
  const near = new IntersectionObserver((list) => {
    if (!face || !list.some((e) => e.isIntersecting)) return;
    near.disconnect(); inkNear = true; setInk();
  }, { rootMargin: '400px' });

  // 처음 보일 때 한 번만 저절로 움직인다
  const watch = new IntersectionObserver((list) => list.forEach((e) => {
    if (!e.isIntersecting) return;
    watch.unobserve(e.target);
    if (calm) return;
    if (e.target.id === 'st-svg' && !strike.seen && strike.set) play(false);
    if (e.target.id === 'mx-svg' && !mix.seen) (async () => {
      for (const p of ['bold', 'bolditalic', 'italic', 'regular']) {
        await wait(700);
        if (mix.seen || !(await glide(PRESET[p]))) return;
      }
    })();
  }), { threshold: 0.6 });

  let face = null;
  window.FontLab = {
    set(next) {                              // {sets, name, bold, italic}
      const first = !face;
      face = { ...next };
      const fail = (e) => { console.error(e); $('st-say').textContent = t('활자 데이터를 받지 못했습니다. 새로 고쳐 주세요.', 'Could not load the slug data. Please reload.'); };
      const ready = setupStrike(!first).catch(fail);
      drawDuel().catch(fail);
      drawMix().catch(fail);
      setInk();
      if (first) near.observe($('ink-text'));
      if (first) ready.then(() => { watch.observe($('st-svg')); watch.observe($('mx-svg')); });
    },
  };
})();
