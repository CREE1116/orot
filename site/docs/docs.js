// 문서 차례
const TOC = [
  ['시작하기', [['설치', 'install.html'], ['기본 사용법', 'usage.html']]],
  ['작동 원리', [['알고리즘 한눈에 보기', 'algorithm.html'], ['입력 변환 과정', 'how.html'], ['후보와 점수 계산', 'score.html'], ['문맥 반영', 'context.html'], ['오타 교정', 'typo.html']]],
  ['정확도', [['벤치마크', 'benchmark.html'], ['다른 입력기와 비교', 'compare.html']]],
];
const here = location.pathname.split('/').pop().replace(/\.html$/, '') + '.html';
const link = (text, href) => {
  const a = document.createElement('a');
  a.textContent = text;
  a.href = href;
  if (href === here) a.setAttribute('aria-current', 'page');
  return a;
};
const side = document.getElementById('side');
for (const [group, pages] of TOC) {
  const box = document.createElement('div');
  const name = document.createElement('b');
  name.textContent = group;
  box.append(name, ...pages.map(([text, href]) => link(text, href)));
  side.append(box);
}
const ready = TOC.flatMap(([, pages]) => pages);
const at = ready.findIndex(([, href]) => href === here);
const pager = document.getElementById('pager');
pager.append(at > 0 ? link('← ' + ready[at - 1][0], ready[at - 1][1]) : '', at < ready.length - 1 ? link(ready[at + 1][0] + ' →', ready[at + 1][1]) : '');
